//! Split a frame along JPEG block boundaries. Workers see immutable
//! slices of the same captured image. No pictures from other frames are queued.
use anyhow::{anyhow, ensure, Result};
use std::io::Write;
use std::sync::{mpsc, Arc};
use vkremote_wire::{game_frame, FramePacket};

const MAX_BYTES: usize = 32 * 1024 * 1024;
type Job = (Arc<FramePacket>, u32, u32);
struct Worker {
    job: mpsc::SyncSender<Job>,
    result: mpsc::Receiver<Option<Vec<u8>>>,
}

pub(super) struct Encoder {
    quality: u8,
    workers: Vec<Worker>,
    parts: Vec<Vec<u8>>,
}

impl Encoder {
    pub fn new(quality: u8, count: u32) -> Result<Self> {
        ensure!((1..=8).contains(&count), "Expected one to eight bands");
        let mut workers = Vec::new();
        if count > 1 {
            for i in 0..count {
                let (job, pending) = mpsc::sync_channel::<Job>(1);
                let (output, result) = mpsc::sync_channel(1);
                std::thread::Builder::new()
                    .name(format!("jpeg{i}"))
                    .spawn(move || {
                        for (image, first, last) in pending {
                            let stride = image.width as usize * 4;
                            let pixels =
                                &image.data[first as usize * stride..last as usize * stride];
                            let data = game_frame::encode(
                                pixels,
                                image.width,
                                last - first,
                                image.format,
                                quality,
                            );
                            drop(image);
                            if output.send(data).is_err() {
                                break;
                            }
                        }
                    })?;
                workers.push(Worker { job, result });
            }
        }
        Ok(Self {
            quality,
            workers,
            parts: Vec::with_capacity(count as usize),
        })
    }

    pub fn encode(&mut self, frame: FramePacket) -> Result<()> {
        self.parts.clear();
        let (w, h) = (frame.width, frame.height);
        ensure!(
            (1..=4096).contains(&w)
                && (1..=4096).contains(&h)
                && frame.data.len() == w as usize * h as usize * 4,
            "Invalid display frame"
        );
        let rows = h.div_ceil(16);
        let chunk = rows.div_ceil((self.workers.len() as u32).max(1));
        let count = if self.quality < 90 {
            rows.div_ceil(chunk)
        } else {
            1
        };
        if count < 2 {
            self.parts.push(
                game_frame::encode(&frame.data, w, h, frame.format, self.quality)
                    .ok_or_else(|| anyhow!("Unsupported display image"))?,
            );
        } else {
            let frame = Arc::new(frame);
            let edge = |part: u32| (chunk * part * 16).min(h);
            for i in 0..count {
                self.workers[i as usize]
                    .job
                    .send((Arc::clone(&frame), edge(i), edge(i + 1)))
                    .map_err(|_| anyhow!("JPEG worker disconnected"))?;
            }
            for worker in &self.workers[..count as usize] {
                self.parts.push(
                    worker
                        .result
                        .recv()?
                        .ok_or_else(|| anyhow!("Unsupported display band"))?,
                );
            }
            let image = super::join::join(&self.parts, w, h, chunk)?;
            self.parts.clear();
            self.parts.push(image);
        }
        ensure!(
            self.parts.iter().map(Vec::len).sum::<usize>() <= MAX_BYTES,
            "Display frame too large"
        );
        Ok(())
    }

    pub fn write(&self, out: &mut impl Write, seq: u32, width: u32, height: u32) -> Result<()> {
        let mut header = [0u8; 20];
        header[..4].copy_from_slice(b"OA01");
        let field = self.parts[0].len();
        for (dst, n) in header[4..]
            .chunks_exact_mut(4)
            .zip([seq, width, height, field as u32])
        {
            dst.copy_from_slice(&n.to_le_bytes());
        }
        out.write_all(&header)?;
        out.write_all(&self.parts[0])?;
        out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::tests::test_frame;

    #[test]
    fn bounded_and_complete_bands_in_order() {
        assert!(Encoder::new(88, 0).is_err());
        assert!(Encoder::new(88, 9).is_err());
        let mut encoder = Encoder::new(88, 4).unwrap();
        for height in [16, 17, 100, 720, 33, 1] {
            let mut image = test_frame();
            image.height = height;
            image.data = [60, 70, 80, 255].repeat((image.width * height) as usize);
            encoder.encode(image).unwrap();
            let mut wire = Vec::new();
            encoder.write(&mut wire, 7, 16, height).unwrap();
            assert_eq!(encoder.parts.len(), 1);
            assert_eq!(&wire[..4], b"OA01");
            let mut offset = 20;
            for expected in &encoder.parts {
                assert_eq!(&wire[offset..offset + expected.len()], expected);
                assert_eq!(&expected[..2], &[0xff, 0xd8]);
                offset += expected.len();
            }
            assert_eq!(offset, wire.len());
        }
    }

    #[test]
    fn parallel_and_serial_jpeg_decode_to_identical_pixels() {
        use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
        use zune_jpeg::JpegDecoder;
        let mut serial = Encoder::new(88, 1).unwrap();
        let mut parallel = Encoder::new(88, 4).unwrap();
        for (w, h) in [
            (16, 32),
            (25, 33),
            (319, 241),
            (400, 400),
            (640, 480),
            (1280, 720),
        ] {
            let mut image = test_frame();
            image.width = w;
            image.height = h;
            image.data = (0..w * h * 4)
                .map(|p| ((p / 5) ^ (p * 11) ^ (p / 997)) as u8)
                .collect();
            serial.encode(image.clone()).unwrap();
            parallel.encode(image).unwrap();
            let decode = |frame: &[u8]| {
                let opts = DecoderOptions::default()
                    .set_max_width(w as usize)
                    .set_max_height(h as usize)
                    .set_strict_mode(true)
                    .jpeg_set_max_scans(1)
                    .jpeg_set_out_colorspace(ColorSpace::BGRA);
                let mut jpeg = JpegDecoder::new_with_options(ZCursor::new(frame), opts);
                let pixels = jpeg.decode().unwrap();
                assert_eq!(pixels.len(), (w * h * 4) as usize);
                pixels
            };
            let a = decode(&serial.parts[0]);
            let b = decode(&parallel.parts[0]);
            assert!(a == b, "Different JPEG pixels at {w}x{h}");
        }
    }

    #[test]
    fn reject_invalid_frame_storage_before_slicing() {
        let mut encoder = Encoder::new(88, 4).unwrap();
        let mut image = test_frame();
        image.height = 90;
        assert!(encoder.encode(image).is_err());
    }
}
