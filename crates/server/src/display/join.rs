//! Join baseline 4:2:0 JPEG slices using ITU-T T.81 restart intervals.
//! The wire still carries a single ordinary JPEG. No pixel recompression.
//! This accepts only the tightly constrained output of our own encoder.
use anyhow::{anyhow, ensure, Result};

#[derive(Debug, PartialEq)]
struct Layout {
    height_at: usize,
    sos: usize,
    entropy: usize,
}

fn be(data: &[u8], at: usize) -> Result<usize> {
    let b = data
        .get(at..at + 2)
        .ok_or_else(|| anyhow!("Truncated JPEG field"))?;
    Ok(u16::from_be_bytes([b[0], b[1]]) as usize)
}

fn layout(data: &[u8], width: u32, height: u32) -> Result<Layout> {
    ensure!(
        data.starts_with(&[255, 216]) && data.ends_with(&[255, 217]),
        "Invalid JPEG delimiters"
    );
    let mut at = 2;
    let mut sof = None;
    while at + 4 <= data.len() {
        ensure!(data[at] == 255, "Invalid JPEG header marker");
        let length = be(data, at + 2)?;
        let end = at + 2 + length;
        ensure!(length >= 2 && end <= data.len() - 2, "Invalid JPEG segment");
        match data[at + 1] {
            0xe0..=0xef | 0xfe | 0xdb | 0xc4 => {}
            0xc0 => {
                ensure!(
                    sof.is_none()
                        && length == 17
                        && data[at + 4] == 8
                        && be(data, at + 5)? == height as usize
                        && be(data, at + 7)? == width as usize
                        && data[at + 9] == 3
                        && data[at + 11] == 0x22
                        && data[at + 14] == 0x11
                        && data[at + 17] == 0x11,
                    "Unexpected JPEG sampling or dimensions"
                );
                sof = Some(at + 5);
            }
            0xda => {
                ensure!(
                    length == 12 && data[at + 4] == 3 && end < data.len() - 2,
                    "Expected one interleaved JPEG scan"
                );
                return Ok(Layout {
                    height_at: sof.ok_or_else(|| anyhow!("Missing JPEG dimensions"))?,
                    sos: at,
                    entropy: end,
                });
            }
            _ => return Err(anyhow!("Unexpected JPEG header segment")),
        }
        at = end;
    }
    Err(anyhow!("Missing JPEG scan"))
}

pub(super) fn join(parts: &[Vec<u8>], width: u32, height: u32, rows: u32) -> Result<Vec<u8>> {
    ensure!(
        (2..=8).contains(&parts.len())
            && (1..=4096).contains(&width)
            && (1..=4096).contains(&height)
            && (1..=256).contains(&rows),
        "Invalid slice layout"
    );
    let lines = rows * 16;
    ensure!(
        height.div_ceil(lines) as usize == parts.len(),
        "Incomplete slice layout"
    );
    let interval = u16::try_from(width.div_ceil(16) * rows)?;
    let first = &parts[0];
    let l = layout(first, width, lines)?;
    let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum::<usize>());
    out.extend_from_slice(&first[..l.sos]);
    out[l.height_at..l.height_at + 2].copy_from_slice(&(height as u16).to_be_bytes());
    out.extend_from_slice(&[0xff, 0xdd, 0, 4]);
    out.extend_from_slice(&interval.to_be_bytes());
    out.extend_from_slice(&first[l.sos..l.entropy]);
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            let part_height = (height - i as u32 * lines).min(lines);
            ensure!(
                layout(part, width, part_height)? == l
                    && first[..l.height_at] == part[..l.height_at]
                    && first[l.height_at + 2..l.entropy] == part[l.height_at + 2..l.entropy],
                "JPEG tables vary between slices"
            );
            out.extend_from_slice(&[0xff, 0xd0 + (i as u8 - 1)]);
        }
        out.extend_from_slice(&part[l.entropy..part.len() - 2]);
    }
    out.extend_from_slice(&[0xff, 0xd9]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_bad_tables_and_sizes() {
        for n in 0..100 {
            assert!(layout(&vec![0xff; n], 16, 16).is_err());
        }
        assert!(join(&[], 16, 16, 1).is_err());
        assert!(join(&[vec![1], vec![2]], 4096, 0, 1).is_err());
    }
}
