//! OA01 frame transport. No sockets, disk I/O or Python in the receive loop.
use std::io::{self, Read, Write};
use std::time::{Duration, Instant};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

const MAX_SIDE: u32 = 4096;
const MAX_PAYLOAD: usize = 32 * 1024 * 1024;
const HEADER: usize = 20;
const INVALID: io::ErrorKind = io::ErrorKind::InvalidData;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub w: u32,
    pub h: u32,
}

impl Size {
    pub fn bytes(self) -> usize {
        self.w as usize * self.h as usize * 4
    }

    /// The swapchain can be scaled by Windows' per-monitor DPI handling.
    pub fn accepts(self, width: i32, height: i32) -> bool {
        let (w, h) = (self.w as i32, self.h as i32);
        width > 0
            && height > 0
            && (w / 2..=4 * w).contains(&width)
            && (h / 2..=4 * h).contains(&height)
            && (w * height - h * width).abs() <= w.max(h)
    }
}

fn header(raw: [u8; HEADER], expected: u32) -> io::Result<(Size, usize)> {
    let field = |at| u32::from_le_bytes(raw[at..at + 4].try_into().unwrap());
    let size = Size {
        w: field(8),
        h: field(12),
    };
    let len = field(16) as usize;
    if &raw[..4] != b"OA01"
        || field(4) != expected
        || !(1..=MAX_SIDE).contains(&size.w)
        || !(1..=MAX_SIDE).contains(&size.h)
        || !(4..=MAX_PAYLOAD).contains(&len)
    {
        return Err(io::Error::new(INVALID, "bad OA01 header or sequence"));
    }
    Ok((size, len))
}

fn decode(data: &[u8], size: Size, pixels: &mut Vec<u8>) -> io::Result<()> {
    if !data.starts_with(&[0xff, 0xd8]) || !data.ends_with(&[0xff, 0xd9]) {
        return Err(io::Error::new(INVALID, "bad JPEG markers"));
    }
    let dims = (size.w as usize, size.h as usize);
    let options = DecoderOptions::default()
        .set_max_width(dims.0)
        .set_max_height(dims.1)
        .set_strict_mode(true)
        .jpeg_set_max_scans(1)
        .jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut image = JpegDecoder::new_with_options(ZCursor::new(data), options);
    image
        .decode_headers()
        .map_err(|_| io::Error::new(INVALID, "bad JPEG header"))?;
    if image.dimensions() != Some(dims) || image.output_buffer_size() != Some(size.bytes()) {
        return Err(io::Error::new(INVALID, "wrong JPEG size"));
    }
    pixels.resize(size.bytes(), 0);
    image
        .decode_into(pixels)
        .map_err(|_| io::Error::new(INVALID, "bad JPEG data"))
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub bytes: usize,
    pub unpack: Duration,
    pub draw: Duration,
    pub ready: Option<Duration>,
}

pub fn receive(
    mut input: impl Read,
    mut output: impl Write,
    mut draw: impl FnMut(Size, &[u8]) -> bool,
    mut record: impl FnMut(Sample) -> io::Result<()>,
) -> io::Result<()> {
    let epoch = Instant::now();
    let mut jpeg = Vec::new();
    let mut pixels = Vec::new();
    let mut seq = 0u32;
    loop {
        let mut raw = [0; HEADER];
        input.read_exact(&mut raw)?;
        seq = seq.wrapping_add(1);
        let (size, len) = header(raw, seq)?;
        jpeg.resize(len, 0);
        input.read_exact(&mut jpeg)?;
        let start = Instant::now();
        decode(&jpeg, size, &mut pixels)?;
        let decoded = Instant::now();
        let shown = draw(size, &pixels);
        let end = Instant::now();
        // One frame in flight. A minimized window still needs flow control.
        // Count actual GDI completions separately from these acknowledgements.
        record(Sample {
            bytes: len + HEADER,
            unpack: decoded - start,
            draw: end - decoded,
            ready: shown.then_some(end - epoch),
        })?;
        output.write_all(&seq.to_le_bytes())?;
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jpeg_encoder::{ColorType, Encoder};

    fn packet(id: u32, w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut data = Vec::new();
        Encoder::new(&mut data, 88)
            .encode(
                &rgb.repeat((w * h) as usize),
                w as u16,
                h as u16,
                ColorType::Rgb,
            )
            .unwrap();
        let mut packet = b"OA01".to_vec();
        for n in [id, w, h, data.len() as u32] {
            packet.extend(n.to_le_bytes());
        }
        packet.extend(data);
        packet
    }

    #[test]
    fn proportional_dpi_only() {
        let s = Size { w: 400, h: 400 };
        assert!(s.accepts(500, 500));
        assert!(s.accepts(400, 400));
        assert!(!s.accepts(0, 0));
        assert!(!s.accepts(400, 450));
        assert!(!s.accepts(i32::MAX, i32::MAX));
        assert!(!s.accepts(5000, 5000));
    }

    #[test]
    fn validate_before_allocating() {
        let valid: [u8; HEADER] = packet(8, 16, 16, [1, 2, 3])[..HEADER].try_into().unwrap();
        assert!(header(valid, 8).is_ok());
        for (off, n) in [
            (0, 1u32),
            (4, 7),
            (8, 0),
            (12, 4097),
            (8, u32::MAX),
            (16, 0),
            (16, 3),
            (16, MAX_PAYLOAD as u32 + 1),
        ] {
            let mut raw = valid;
            raw[off..off + 4].copy_from_slice(&n.to_le_bytes());
            assert!(header(raw, 8).is_err());
        }
    }

    struct Split<'a>(&'a [u8]);
    impl Read for Split<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(3);
            self.0.read(&mut buf[..n])
        }
    }

    #[test]
    fn fragmented_stream_resize_bgra_and_misses() {
        let mut raw = packet(1, 16, 16, [210, 70, 20]);
        raw.extend(packet(2, 31, 17, [210, 70, 20]));
        let mut ack = Vec::new();
        let mut samples = Vec::new();
        let err = receive(
            Split(&raw),
            &mut ack,
            |size, pixels| {
                assert_eq!(pixels.len(), size.bytes());
                for pair in pixels.chunks_exact(4) {
                    for (value, reference) in pair.iter().zip([20, 70, 210, 255]) {
                        assert!(value.abs_diff(reference) <= 4);
                    }
                }
                size.w == 16
            },
            |s| {
                samples.push(s);
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(ack, [1, 0, 0, 0, 2, 0, 0, 0]);
        assert_eq!(samples.len(), 2);
        assert!(samples[0].ready.is_some() && samples[1].ready.is_none());
        assert_eq!(samples.iter().map(|s| s.bytes).sum::<usize>(), raw.len());
    }

    #[test]
    fn no_ack_for_corrupt_reordered_or_truncated_frames() {
        let valid = packet(1, 16, 16, [240, 12, 70]);
        let mut bad_dim = valid.clone();
        bad_dim[8] = 17;
        let mut bad_end = valid.clone();
        *bad_end.last_mut().unwrap() = 0;
        let mut invalid = valid.clone();
        invalid[22..valid.len() - 2].fill(0);
        for raw in [
            bad_dim,
            bad_end,
            invalid,
            packet(2, 16, 16, [0; 3]),
            valid[..19].to_vec(),
            valid[..valid.len() - 1].to_vec(),
        ] {
            let mut ack = vec![];
            assert!(receive(&raw[..], &mut ack, |_, _| panic!(), |_| panic!()).is_err());
            assert!(ack.is_empty());
        }
    }
}
