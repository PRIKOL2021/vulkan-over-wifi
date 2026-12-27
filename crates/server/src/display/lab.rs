//! Opt-in lab build only. Store exactly three short sequences from the
//! controlled OpenArena timedemo, never from a regular application session.
use anyhow::{ensure, Result};
use std::io::Write;
use std::path::PathBuf;
use vkremote_wire::{Format, FramePacket};

pub const BEGINS: [u32; 3] = [360, 1320, 2480];
pub const COUNT: u32 = 96;
pub const W: u32 = 1280;
pub const H: u32 = 720;
pub const LEN: usize = W as usize * H as usize * 4;

pub fn folder(id: &str) -> Result<PathBuf> {
    ensure!(id.len() == 24 && id.bytes().all(|b| b.is_ascii_hexdigit()), "Invalid sample key");
    let path = PathBuf::from("/dev/shm").join(format!("v100-codecs-{id}"));
    ensure!(path.is_dir() && !path.is_symlink(), "Temporary sample storage unavailable");
    Ok(path)
}

pub struct Study {
    dest: Option<PathBuf>,
    count: u32,
}

impl Study {
    pub fn from_env() -> Result<Self> {
        let dest = std::env::var("V100_OA_SAMPLE").ok().map(|id| folder(&id)).transpose()?;
        Ok(Self { dest, count: 0 })
    }

    pub fn observe(&mut self, seq: u32, frame: &FramePacket) -> Result<()> {
        let Some(dest) = &self.dest else { return Ok(()) };
        if !BEGINS.iter().any(|&begin| (begin..begin + COUNT).contains(&seq)) {
            return Ok(());
        }
        ensure!(self.count < 3 * COUNT && frame.width == W && frame.height == H && frame.data.len() == LEN,
                "Unexpected dimensions or count");
        let mut file = std::fs::File::create_new(dest.join(format!("{seq}.bgra")))?;
        match frame.format {
            Format::B8G8R8A8Srgb | Format::B8G8R8A8Unorm => file.write_all(&frame.data)?,
            Format::R8G8B8A8Srgb | Format::R8G8B8A8Unorm => {
                let mut copy = frame.data.clone();
                for p in copy.chunks_exact_mut(4) { p.swap(0, 2); }
                file.write_all(&copy)?;
            }
            _ => anyhow::bail!("Unsupported format"),
        }
        self.count += 1;
        Ok(())
    }
}

use std::ffi::c_void;
use std::ptr::NonNull;

extern "C" {
    fn video_open(codec: i32, rate: i32, preset: i32, quality: i32, decode: i32, status: *mut i32) -> *mut c_void;
    fn video_close(s: *mut c_void);
    fn video_encode(s: *mut c_void, pixels: *const u8, data: *mut *const u8, key: *mut i32) -> i32;
    fn video_reference(s: *mut c_void, out: *mut u8) -> i32;
    fn video_replay(s: *mut c_void, data:*const u8, size:i32, out:*mut u8) -> i32;
}

pub struct Native(NonNull<c_void>);

impl Native {
    pub fn new(kind: &str, rate: i32, preset: i32, quality: i32, decode: bool) -> Result<Self> {
        let id = match kind {
            "h264" => 1,
            "hevc" => 2,
            "turbo" => 3,
            _ => anyhow::bail!("Unknown codec"),
        };
        let mut status = 0;
        // The C shim owns the AV objects. The pointer never leaves this thread.
        let ptr = unsafe { video_open(id, rate, preset, quality, decode as i32, &mut status) };
        let ptr = NonNull::new(ptr).ok_or_else(|| anyhow::anyhow!("{kind} init failed ({status})"))?;
        Ok(Self(ptr))
    }

    pub fn encode<'a>(&'a mut self, bgra: &[u8]) -> Result<(&'a [u8], bool)> {
        ensure!(bgra.len() == LEN, "Invalid source");
        let mut data = std::ptr::null();
        let mut key = 0;
        // The encoder owns this packet until the next call or Drop, guarded by &mut self.
        let size = unsafe { video_encode(self.0.as_ptr(), bgra.as_ptr(), &mut data, &mut key) };
        ensure!(!data.is_null() && (4..=8388608).contains(&size), "Encoder returned {size}");
        Ok((unsafe { std::slice::from_raw_parts(data, size as usize) }, key != 0))
    }

    pub fn reference(&mut self, out: &mut [u8]) -> Result<()> {
        ensure!(out.len() == LEN, "Invalid reference output");
        let rc = unsafe { video_reference(self.0.as_ptr(), out.as_mut_ptr()) };
        ensure!(rc == 0, "Immediate decode failed ({rc})");
        Ok(())
    }
    pub fn replay(&mut self, data:&[u8], out:&mut [u8]) -> Result<()> {
        ensure!(out.len() == LEN && (5..=8388608).contains(&data.len()), "Invalid sample size");
        let rc = unsafe { video_replay(self.0.as_ptr(),data.as_ptr(),data.len() as i32,out.as_mut_ptr()) };
        ensure!(rc == 0, "Stream replay failed ({rc})");
        Ok(())
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        unsafe { video_close(self.0.as_ptr()) };
    }
}

pub struct Baseline(super::bands::Encoder);

pub fn frame(raw: Vec<u8>) -> FramePacket {
    FramePacket { swapchain_id: 0, image_index: 0, width: W, height: H,
                  format: Format::B8G8R8A8Unorm, data: raw }
}

impl Baseline {
    pub fn new(q: u8) -> Result<Self> {
        Ok(Self(super::bands::Encoder::new(q, 4)?))
    }

    pub fn encode(&mut self, input: FramePacket) -> Result<()> {
        self.0.encode(input)
    }

    pub fn bytes(&self, out: &mut Vec<u8>) -> Result<()> {
        out.clear();
        self.0.write(out, 1, W, H)
    }
}

pub struct Live {
    magic: &'static [u8;4],
    native: Native,
    packet: Vec<u8>,
    omit_filler: bool,
}

impl Live {
    pub fn from_env() -> Result<Option<Self>> {
        let Ok(codec) = std::env::var("V100_OA_CODEC") else { return Ok(None); };
        ensure!(std::env::var_os("V100_OA_SAMPLE").is_none(),"Cannot record data in live mode");
        let magic = match codec.as_str() {
            "h264" => b"V264",
            "hevc" => b"V265",
            "turbo" => b"OA01",
            _ => anyhow::bail!("Unknown codec"),
        };
        let quality = std::env::var("V100_WIFI_PIPELINE")?.parse::<i32>()?;
        let rate = std::env::var("V100_OA_MBPS")?.parse::<i32>()?;
        let preset = std::env::var("V100_OA_PRESET")?.parse::<i32>()?;
        ensure!(matches!(rate,8|16|24|32) && matches!(preset,1|4));
        let native = Native::new(&codec,rate,preset,quality,false)?;
        let omit_filler = codec == "h264" && std::env::var("V100_OA_COMPACT").as_deref() == Ok("1");
        Ok(Some(Self {magic,native,packet:Vec::with_capacity(192*1024),omit_filler}))
    }

    pub fn encode(&mut self, mut frame:FramePacket)->Result<()> {
        ensure!(frame.width==W && frame.height==H && frame.data.len()==LEN, "Only 1280x720 in this lab");
        match frame.format {
            Format::B8G8R8A8Srgb | Format::B8G8R8A8Unorm => (),
            Format::R8G8B8A8Srgb | Format::R8G8B8A8Unorm => {
                for pixel in frame.data.chunks_exact_mut(4) {pixel.swap(0,2);}
            }
            _ => anyhow::bail!("Unsupported image format"),
        }
        let (bytes, _) = self.native.encode(&frame.data)?;
        self.packet.clear();
        self.packet.extend_from_slice(if self.omit_filler { compact_h264(bytes) } else { bytes });
        Ok(())
    }

    pub fn write(&self, out: &mut impl Write, seq:u32)->Result<()> {
        let mut header=[0u8;20];
        header[..4].copy_from_slice(self.magic);
        for (dst,n) in header[4..].chunks_exact_mut(4).zip([seq, W, H, self.packet.len() as u32]) {
            dst.copy_from_slice(&n.to_le_bytes());
        }
        out.write_all(&header)?;
        out.write_all(&self.packet)?;
        out.flush()?;
        Ok(())
    }
}

/// NVENC CBR may append an Annex B type-12 filler_data_rbsp NAL unit.
/// Only drop a complete, canonical trailing unit. Keep all slice, SPS, PPS
/// and SEI data. This transport is not intended for CBR file muxing.
pub fn compact_h264(data: &[u8]) -> &[u8] {
    let Some(tail) = data.strip_suffix(&[0x80]) else { return data };
    let Some(end) = tail.iter().rposition(|b| *b != 0xff) else { return data };
    let header = &tail[..=end];
    let prefix = header.strip_suffix(&[0,0,0,1,12]).or_else(|| header.strip_suffix(&[0,0,1,12]));
    match prefix {
        Some(remaining) if remaining.len() >= 5 &&
            (remaining.starts_with(&[0,0,0,1]) || remaining.starts_with(&[0,0,1])) => remaining,
        _ => data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn trim_only_last_filler_nal() {
        let coded = [0,0,0,1,0x65,0x91,0x80];
        for marker in [&[0,0,0,1,12][..], &[0,0,1,12][..]] {
            for n in [0,1,12000] {
                let mut packet=coded.to_vec();
                packet.extend_from_slice(marker);
                packet.extend(vec![255; n]);
                packet.push(0x80);
                assert_eq!(compact_h264(&packet), &coded);
                packet.push(0);
                assert_eq!(compact_h264(&packet), packet);
            }
        }
        for bad in [&[][..], &[0,0,1,12,255,128], &[0,0,1,5,0,0,0,1,6,255,128],
                    &[0,0,1,5,0x83,0,0,1,12,7,128], &[1,2,3,4,5,0,0,1,12,0xff,0x80]] {
            assert_eq!(compact_h264(bad), bad);
        }
    }
}
