//! VCZ3: choose the command history before ordinary per-message compression.
//! This stream is scoped to one authenticated ICD connection. Dropping it
//! discards the history; no end-of-frame bytes are sent on disconnect.
use super::{bad, COMPRESSION_FLAG, HEADER, HISTORY, MAX_RAW, MAX_WIRE};
use crate::framing::{write_encoded_sync, write_msg_sync, ProtocolError};
use crate::Request;
use std::io::{self, Write};
use std::time::Instant;
use xxhash_rust::xxh3::xxh3_64_with_seed;
use zstd::stream::Encoder;
use zstd::zstd_safe::CParameter;

pub(super) const MIN_RAW: usize = 4096;
const FRONT: usize = HEADER + 4;

fn has_upload(request: &Request) -> bool {
    match request {
        // The current ICD splits uploads into groups of 32 chunks and
        // submits an empty dirty_memory vector after WriteMemoryRanges.
        Request::WriteMemoryRanges { diffs } => !diffs.is_empty(),
        Request::QueueSubmit { dirty_memory, .. } => !dirty_memory.is_empty(),
        _ => false,
    }
}

fn eligible(request: &Request) -> bool {
    // The ICD emits a flat batch. Waits, queries and resource creation
    // retain normal framing, including exact next-fence matches.
    match request {
        Request::CommandBatch { commands } => commands.iter().rev().any(has_upload),
        _ => has_upload(request),
    }
}

pub struct CommandWriter {
    encoder: Encoder<'static, Vec<u8>>,
    seq: u32,
    broken: bool,
    timing: bool,
}

impl CommandWriter {
    pub fn new(timing: bool) -> io::Result<Self> {
        let mut encoder = Encoder::new(Vec::new(), -4)?;
        encoder.set_parameter(CParameter::WindowLog(23))?;
        encoder.set_parameter(CParameter::HashLog(17))?;
        Ok(Self { encoder, seq: 0, broken: false, timing })
    }

    pub fn write<W: Write>(
        &mut self,
        writer: &mut W,
        request: &Request,
    ) -> Result<usize, ProtocolError> {
        if self.broken {
            return Err(bad("Discard a failed command writer"));
        }
        self.broken = true;
        let size = if eligible(request) {
            let raw = postcard::to_allocvec(request)?;
            if (MIN_RAW..=MAX_RAW).contains(&raw.len()) {
                self.write_history(writer, &raw)?
            } else {
                write_encoded_sync(writer, raw)?
            }
        } else {
            write_msg_sync(writer, request)?
        };
        self.broken = false;
        Ok(size)
    }

    fn write_history<W: Write>(&mut self, writer: &mut W, raw: &[u8]) -> Result<usize, ProtocolError> {
        let start = self.timing.then(Instant::now);
        let id = self.seq.checked_add(1).ok_or_else(|| bad("History exhausted"))?;
        // Reserve the prefix in the encoder's output. Reuse its capacity and
        // send one contiguous record, even on expansion: fallback is no
        // longer possible once this command has advanced the history.
        self.encoder.get_mut().resize(FRONT, 0);
        self.encoder.write_all(raw)?;
        self.encoder.flush()?;
        let packet = self.encoder.get_mut();
        if !(FRONT + 1..=MAX_WIRE + 4).contains(&packet.len()) {
            return Err(bad("Invalid driver history block size"));
        }
        let micros = start.map_or(0, |t| t.elapsed().as_micros().min(u32::MAX as u128) as u32);
        let seed = (u64::from(micros) << 32) | u64::from(id);
        let check = xxh3_64_with_seed(raw, seed);
        let word = (packet.len() as u32 - 4) | HISTORY | COMPRESSION_FLAG;
        packet[..4].copy_from_slice(&word.to_le_bytes());
        packet[4..8].copy_from_slice(b"VCZ3");
        packet[8..12].copy_from_slice(&id.to_le_bytes());
        packet[12..16].copy_from_slice(&micros.to_le_bytes());
        packet[16..20].copy_from_slice(&(raw.len() as u32).to_le_bytes());
        packet[20..FRONT].copy_from_slice(&check.to_le_bytes());
        writer.write_all(packet)?;
        writer.flush()?;
        self.seq = id;
        Ok(packet.len())
    }
}

#[cfg(test)]
mod tests;
