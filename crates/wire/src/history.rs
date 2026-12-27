//! Optional inter-request Zstandard history for a single authenticated client.
//! A record contains the same postcard bytes as a normal request. It cannot
//! cache a Vulkan result, change a handle or suppress a request. Plain requests
//! never enter the compressor history. Drop the decoder on any stream error.
use crate::framing::{read_msg, ProtocolError, COMPRESSION_FLAG, DEFAULT_MAX_FRAME_SIZE};
use serde::de::DeserializeOwned;
use std::io;
use std::time::Instant;
use tokio::io::{AsyncRead, AsyncReadExt};
use xxhash_rust::xxh3::xxh3_64_with_seed;
use zstd::stream::raw::{Decoder, Operation};
use zstd::zstd_safe::DParameter;

mod writer;
pub use writer::CommandWriter;

const HISTORY: u32 = 1 << 30;
const HEADER: usize = 24;
const MAX_INPUT: usize = 2 << 20;
const MAX_RAW: usize = 8 << 20;
const MAX_WIRE: usize = (9 << 20) + HEADER;
const MAX_PIECES: usize = 64;
const MAX_WINDOW_LOG: u32 = 24;

fn bad(why: &'static str) -> ProtocolError {
    io::Error::new(io::ErrorKind::InvalidData, why).into()
}

#[derive(Debug)]
pub struct Receipt {
    pub id: u32,
    /// Original independent packet size for VCZ1/2, absent for VCZ3.
    pub original: u32,
    pub driver_pack_us: Option<u32>,
    pub raw: usize,
    pub wire: usize,
    pub restore_us: u128,
}

pub struct CommandHistory {
    native: bool,
    decoder: Decoder<'static>,
    last: u32,
    broken: bool,
    input: Vec<u8>,
    output: Vec<u8>,
}

impl CommandHistory {
    pub fn new() -> io::Result<Self> {
        Self::with_format(false)
    }

    /// VCZ3 is opt-in. Mixing formats within one session is a protocol error.
    pub fn from_driver() -> io::Result<Self> {
        Self::with_format(true)
    }

    fn with_format(native: bool) -> io::Result<Self> {
        let mut decoder = Decoder::new()?;
        decoder.set_parameter(DParameter::WindowLogMax(MAX_WINDOW_LOG))?;
        Ok(Self {
            native,
            decoder,
            last: 0,
            broken: false,
            input: Vec::new(),
            output: Vec::new(),
        })
    }

    pub async fn read<R: AsyncRead + Unpin, T: DeserializeOwned>(
        &mut self,
        io: &mut R,
    ) -> Result<(T, Option<Receipt>), ProtocolError> {
        if self.broken {
            return Err(bad("Discard a failed history"));
        }
        self.broken = true;
        let mut head = [0u8; 4];
        io.read_exact(&mut head).await?;
        let word = u32::from_le_bytes(head);
        if word & HISTORY == 0 {
            let mut plain = (&head[..]).chain(io);
            let request = read_msg(&mut plain, DEFAULT_MAX_FRAME_SIZE).await?;
            self.broken = false;
            return Ok((request, None));
        }
        let count = (word & !(HISTORY | COMPRESSION_FLAG)) as usize;
        if word & COMPRESSION_FLAG == 0 || count > MAX_WIRE {
            return Err(bad("Bad history record size or flags"));
        }
        // VCZ2 streams parts of ONE request as soon as the encoder emits
        // them. No intermediate replies or additional Vulkan dispatches.
        // Length zero is reserved for this form. VCZ1 has a known size.
        let mut overhead = 0;
        if count == 0 {
            if self.native {
                return Err(bad("Missing driver record length"));
            }
            self.input.resize(HEADER, 0);
            io.read_exact(&mut self.input[..12]).await?;
            if &self.input[..4] != b"VCZ2" {
                return Err(bad("Invalid streaming history version"));
            }
            for piece in 0..=MAX_PIECES {
                let size = io.read_u32_le().await? as usize;
                overhead += 4;
                if size == 0 {
                    if piece == 0 {
                        return Err(bad("Empty history request"));
                    }
                    break;
                }
                let start = self.input.len();
                if piece == MAX_PIECES || size > MAX_WIRE-start {
                    return Err(bad("Too many history bytes or pieces"));
                }
                self.input.resize(start + size, 0);
                io.read_exact(&mut self.input[start..]).await?;
            }
            io.read_exact(&mut self.input[12..HEADER]).await?;
        } else {
            if count <= HEADER {
                return Err(bad("Missing history payload"));
            }
            self.input.resize(count, 0);
            io.read_exact(&mut self.input).await?;
            let version = if self.native { b"VCZ3" } else { b"VCZ1" };
            if &self.input[..4] != version {
                return Err(bad("Invalid history version"));
            }
        }
        let started = Instant::now();
        let data = &self.input;
        let u32_at = |i| u32::from_le_bytes(data[i..i+4].try_into().unwrap());
        let id = u32_at(4);
        // A driver packet has never been independently compressed. The
        // third field reports encoding time instead of a hypothetical size.
        let meta = u32_at(8);
        let (original, driver_pack_us, seed) = if self.native {
            (0, Some(meta), (u64::from(meta) << 32) | u64::from(id))
        } else {
            (meta, None, u64::from(meta))
        };
        let raw = u32_at(12) as usize;
        let check = u64::from_le_bytes(data[16..24].try_into().unwrap());
        if self.last.checked_add(1) != Some(id)
            || (!self.native && !(5..=MAX_INPUT).contains(&(original as usize)))
            || !(1..=MAX_RAW).contains(&raw)
            || (self.native && raw < writer::MIN_RAW)
        {
            return Err(bad("Invalid history sequence, version or length"));
        }
        // One spare byte detects a command expanding past the declared size.
        // Every packet ends in a complete non-final block. The encoder has
        // performed ZSTD_flushStream, so the next command is never needed.
        self.output.resize(raw+1, 0);
        let payload = &data[HEADER..];
        let status = self.decoder.run_on_buffers(payload, &mut self.output)?;
        if status.bytes_read != payload.len()
            || status.bytes_written != raw
            || status.remaining == 0
            || xxh3_64_with_seed(&self.output[..raw], seed) != check
        {
            return Err(bad("History data mismatch"));
        }
        let receipt = Receipt {id, original, driver_pack_us, raw, wire: data.len()+4+overhead, restore_us: started.elapsed().as_micros()};
        let (request, tail) = postcard::take_from_bytes(&self.output[..raw])?;
        if !tail.is_empty() {
            return Err(bad("Trailing bytes after command"));
        }
        self.last = id;
        self.broken = false;
        Ok((request, Some(receipt)))
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn segment(out: &[u8], raw: &[u8], id: u32) -> Vec<u8> {
        let header = (out.len()+HEADER) as u32 | COMPRESSION_FLAG | HISTORY;
        let mut frame = header.to_le_bytes().to_vec();
        frame.extend_from_slice(b"VCZ1");
        frame.extend_from_slice(&id.to_le_bytes());
        frame.extend_from_slice(&8192u32.to_le_bytes());
        frame.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        frame.extend_from_slice(&xxh3_64_with_seed(raw, 8192).to_le_bytes());
        frame.extend_from_slice(out);
        frame
    }

    fn packets() -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        let msg = (0..64000).map(|i| ((i * 13 + i/7) & 255) as u8).collect::<Vec<_>>();
        let mut raw = postcard::to_allocvec(&msg).unwrap();
        let mut enc = zstd::stream::Encoder::new(Vec::new(),1).unwrap();
        enc.write_all(&raw).unwrap();
        enc.flush().unwrap();
        let n = enc.get_ref().len();
        let a = segment(enc.get_ref(),&raw,1);
        raw[8192] ^= 0x7f;
        enc.write_all(&raw).unwrap();
        enc.flush().unwrap();
        let b = segment(&enc.get_ref()[n..],&raw,2);
        (msg,a,b)
    }

    #[tokio::test]
    async fn exact_replay_with_an_interleaved_plain_command() {
        let (original,a,b) = packets();
        let mut data = a;
        crate::framing::write_msg_sync(&mut data,&73u8).unwrap();
        data.extend_from_slice(&b);
        let mut reader = &data[..];
        let mut h = CommandHistory::new().unwrap();
        let (val,receipt) = h.read::<_,Vec<u8>>(&mut reader).await.unwrap();
        assert_eq!(val,original);
        assert_eq!(receipt.unwrap().id,1);
        assert_eq!(h.read::<_,u8>(&mut reader).await.unwrap().0,73);
        let (val,receipt) = h.read::<_,Vec<u8>>(&mut reader).await.unwrap();
        let mut expected = original;
        expected[8189] ^= 0x7f;
        assert_eq!(val,expected);
        assert_eq!(receipt.unwrap().wire,b.len());
        assert!(reader.is_empty());
    }

    #[tokio::test]
    async fn duplicate_or_missing_id_is_not_a_valid_history() {
        let (_,a,b) = packets();
        let mut h = CommandHistory::new().unwrap();
        assert!(h.read::<_,Vec<u8>>(&mut &b[..]).await.is_err());
        assert!(h.read::<_,Vec<u8>>(&mut &a[..]).await.is_err());
        let mut h = CommandHistory::new().unwrap();
        assert!(h.read::<_,Vec<u8>>(&mut &a[..]).await.is_ok());
        assert!(h.read::<_,Vec<u8>>(&mut &a[..]).await.is_err());
    }

fn pieces(frame: &[u8]) -> Vec<u8> {
        let mut next = (COMPRESSION_FLAG | HISTORY).to_le_bytes().to_vec();
        next.extend_from_slice(b"VCZ2");
        next.extend_from_slice(&frame[8..16]);
        for part in frame[28..].chunks((frame.len()-28).div_ceil(3)) {
            next.extend_from_slice(&(part.len() as u32).to_le_bytes());
            next.extend_from_slice(part);
        }
        next.extend_from_slice(&0u32.to_le_bytes());
        next.extend_from_slice(&frame[16..28]);
        next
    }

    #[tokio::test]
    async fn progressive_and_whole_records_share_exactly_one_history() {
        let (original,a,b) = packets();
        for (one,two) in [(pieces(&a), b.clone()),(a.clone(),pieces(&b)),(pieces(&a),pieces(&b))] {
            let mut h = CommandHistory::new().unwrap();
            let (msg, counters) = h.read::<_,Vec<u8>>(&mut &one[..]).await.unwrap();
            assert_eq!(msg,original);
            assert_eq!(counters.unwrap().wire,one.len());
            let (mut value, counters) = h.read::<_,Vec<u8>>(&mut &two[..]).await.unwrap();
            value[8189] ^= 0x7f;
            assert_eq!(value,original);
            assert_eq!(counters.unwrap().wire,two.len());
        }
    }

    #[tokio::test]
    async fn truncated_or_excessive_pieces_are_rejected() {
        let (_,a,_) = packets();
        let data = pieces(&a);
        let mut too_many = data[..16].to_vec();
        for _ in 0..=MAX_PIECES {
            too_many.extend_from_slice(&[1,0,0,0,0]);
        }
        let mut huge = data[..16].to_vec();
        huge.extend_from_slice(&u32::MAX.to_le_bytes());
        let mut empty = data[..16].to_vec();
        empty.extend_from_slice(&[0;16]);
        for v in [empty, huge, too_many, data[..data.len()-1].to_vec()] {
            let mut h = CommandHistory::new().unwrap();
            assert!(h.read::<_,Vec<u8>>(&mut &v[..]).await.is_err());
            assert!(h.read::<_,Vec<u8>>(&mut &a[..]).await.is_err());
        }
    }


    #[tokio::test]
    async fn damaged_or_unbounded_data_is_rejected() {
        let (_,a,_) = packets();
        for index in [3,4,8,12,15,16,19,20,27,28] {
            let mut bad = a.clone();
            bad[index] ^= 0x80;
            let mut h = CommandHistory::new().unwrap();
            assert!(h.read::<_,Vec<u8>>(&mut &bad[..]).await.is_err(),"byte {index}");
        }
        let mut h = CommandHistory::new().unwrap();
        assert!(h.read::<_,Vec<u8>>(&mut &a[..a.len()-1]).await.is_err());
        let mut h = CommandHistory::new().unwrap();
        assert!(h.read::<_,Vec<u8>>(&mut &u32::MAX.to_le_bytes()[..]).await.is_err());
    }

#[tokio::test]
    async fn a_finished_zstd_frame_cannot_silently_reset_the_history() {
        let raw = [3u8];
        let encoded = zstd::encode_all(&raw[..], 1).unwrap();
        let data = segment(&encoded, &raw, 1);
        let mut h = CommandHistory::new().unwrap();
        assert!(h.read::<_,u8>(&mut &data[..]).await.is_err());
    }

    #[tokio::test]
    async fn complete_bytes_must_decode_to_exactly_one_command() {
        let raw = [4u8, 8u8];
        let mut encoder = zstd::stream::Encoder::new(Vec::new(),1).unwrap();
        encoder.write_all(&raw).unwrap();
        encoder.flush().unwrap();
        let data = pieces(&segment(encoder.get_ref(),&raw,1));
        let mut h = CommandHistory::new().unwrap();
        assert!(h.read::<_,u8>(&mut &data[..]).await.is_err());
    }

    #[tokio::test]
    async fn a_damaged_streaming_trailer_is_fatal() {
        let (_,a,_) = packets();
        let mut data = pieces(&a);
        let last = data.len()-1;
        data[last] ^= 0x40;
        let mut h = CommandHistory::new().unwrap();
        assert!(h.read::<_,Vec<u8>>(&mut &data[..]).await.is_err());
        assert!(h.read::<_,Vec<u8>>(&mut &a[..]).await.is_err());
    }


    #[tokio::test]
    async fn no_history_flag_is_compatible_with_ordinary_zstd() {
        let msg = vec![44u8;8000];
        let mut packet = vec![];
        crate::framing::write_msg_sync(&mut packet,&msg).unwrap();
        let mut h = CommandHistory::new().unwrap();
        let (v,receipt) = h.read::<_,Vec<u8>>(&mut &packet[..]).await.unwrap();
        assert_eq!(msg,v);
        assert!(receipt.is_none());
    }
}
