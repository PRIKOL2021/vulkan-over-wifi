//! Optional, lossy display transport for opaque game windows. Image uploads,
//! mapped buffers and Vulkan screenshots never pass through this codec.
use crate::Format;

const MAX_SIDE: u32 = 4096;
const DISPLAY_FLAG: u32 = 0x4000_0000;

/// Private link between the SSH server and the local window helper. The ICD
/// always receives an ordinary uncompressed v3 QueuePresentResult. Keep the
/// postcard layout in Rust, so the helper only has to replace the pixel array.
#[cfg(feature = "frame-encode")]
pub fn display_packet(response: &crate::Response, quality: u8) -> Option<Vec<u8>> {
    use crate::{FramePacket, Response};
    let Response::QueuePresentResult { result: 0, frame: Some(frame) } = response else {
        return None;
    };
    let (w, h) = (frame.width, frame.height);
    let jpeg = encode(&frame.data, w, h, frame.format, quality)?;
    // The local decoder always produces a top-down BGRA bitmap.
    let header = FramePacket {
        swapchain_id: frame.swapchain_id, image_index: frame.image_index,
        width: w, height: h,
        format: match frame.format {
            Format::B8G8R8A8Srgb | Format::R8G8B8A8Srgb => Format::B8G8R8A8Srgb,
            _ => Format::B8G8R8A8Unorm,
        },
        data: vec![],
    };
    let mut prefix = postcard::to_allocvec(&Response::QueuePresentResult {
        result: 0, frame: Some(header),
    }).ok()?;
    // The final field is serde_bytes. Replace its empty length with the real
    // decoded byte count, then the Windows helper appends exactly this many bytes.
    if prefix.pop()? != 0 { return None; }
    prefix.extend(postcard::to_allocvec(&frame.data.len()).ok()?);
    let size = 12 + prefix.len() + jpeg.len();
    if size > 32 * 1024 * 1024 { return None; }
    let mut packet = Vec::with_capacity(size + 4);
    for field in [DISPLAY_FLAG | size as u32, w, h, prefix.len() as u32] {
        packet.extend_from_slice(&field.to_le_bytes());
    }
    packet.extend_from_slice(&prefix);
    packet.extend_from_slice(&jpeg);
    Some(packet)
}

fn pixel_bytes(width: u32, height: u32) -> Option<usize> {
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    Some(width as usize * height as usize * 4)
}

#[cfg(feature = "frame-encode")]
pub fn encode(
    pixels: &[u8],
    width: u32,
    height: u32,
    format: Format,
    quality: u8,
) -> Option<Vec<u8>> {
    use jpeg_encoder::{ColorType, Encoder};
    if pixels.len() != pixel_bytes(width, height)? || !(1..=100).contains(&quality) {
        return None;
    }
    let order = match format {
        Format::B8G8R8A8Unorm | Format::B8G8R8A8Srgb => ColorType::Bgra,
        Format::R8G8B8A8Unorm | Format::R8G8B8A8Srgb => ColorType::Rgba,
        _ => return None,
    };
    let mut packet = Vec::with_capacity(pixels.len() / 16);
    Encoder::new(&mut packet, quality)
        .encode(pixels, width as u16, height as u16, order)
        .ok()?;
    Some(packet)
}

#[cfg(feature = "frame-decode")]
pub fn decode(frame: &mut crate::FramePacket) -> Option<()> {
    use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
    use zune_jpeg::JpegDecoder;
    let len = pixel_bytes(frame.width, frame.height)?;
    let order = match frame.format {
        Format::B8G8R8A8Unorm | Format::B8G8R8A8Srgb => ColorSpace::BGRA,
        Format::R8G8B8A8Unorm | Format::R8G8B8A8Srgb => ColorSpace::RGBA,
        _ => return None,
    };
    let dims = (frame.width as usize, frame.height as usize);
    let options = DecoderOptions::default()
        .set_max_width(dims.0)
        .set_max_height(dims.1)
        .jpeg_set_out_colorspace(order);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(&frame.data), options);
    decoder.decode_headers().ok()?;
    if decoder.dimensions()? != dims || decoder.output_buffer_size()? != len {
        return None;
    }
    let mut pixels = vec![0; len];
    decoder.decode_into(&mut pixels).ok()?;
    frame.data = pixels;
    Some(())
}

#[cfg(all(test, feature = "frame-encode", feature = "frame-decode"))]
mod tests {
    use super::*;
    use crate::FramePacket;

    #[test]
    fn game_display_header_restores_an_original_v3_response() {
        use crate::Response;
        let frame = FramePacket {
            swapchain_id: 98765, image_index: 2, width: 321, height: 201,
            format: Format::B8G8R8A8Unorm, data: [64, 128, 192, 255].repeat(321 * 201),
        };
        let original = Response::QueuePresentResult { result: 0, frame: Some(frame.clone()) };
        let packet = display_packet(&original, 88).unwrap();
        let word = |i: usize| u32::from_le_bytes(packet[i..i+4].try_into().unwrap());
        assert_eq!(word(0), DISPLAY_FLAG | (packet.len() as u32 - 4));
        assert_eq!((word(4), word(8)), (321, 201));
        let offset = 16 + word(12) as usize;
        let mut restored = packet[16..offset].to_vec();
        restored.extend_from_slice(&frame.data);
        assert_eq!(postcard::from_bytes::<Response>(&restored).unwrap(), original);
        let mut view = FramePacket { data: packet[offset..].to_vec(), ..frame };
        assert!(decode(&mut view).is_some());
        assert!(display_packet(&Response::Success, 88).is_none());
    }

    #[test]
    fn game_frame_roundtrip_preserves_channel_order_and_size() {
        for format in [
            Format::B8G8R8A8Unorm, Format::R8G8B8A8Unorm,
            Format::B8G8R8A8Srgb, Format::R8G8B8A8Srgb,
        ] {
            let pixel = [12u8, 64, 224, 255];
            let source = pixel.repeat(127 * 63);
            let data = encode(&source, 127, 63, format, 87).unwrap();
            assert!(data.len() < source.len());
            let mut frame = FramePacket {
                swapchain_id: 1, image_index: 0, width: 127, height: 63, format, data,
            };
            decode(&mut frame).unwrap();
            assert_eq!(frame.data.len(), source.len());
            assert!(frame.data.iter().zip(source).all(|(&x, y)| x.abs_diff(y) <= 4));
        }
    }

    #[test]
    fn game_frame_rejects_bad_dimensions_and_data_before_display() {
        let format = Format::B8G8R8A8Unorm;
        assert!(encode(&[0; 8], 1, 1, format, 90).is_none());
        assert!(encode(&[0; 4], 1, 1, Format::D32Sfloat, 90).is_none());
        let data = encode(&[0; 1024], 16, 16, format, 88).unwrap();
        let mut frame = FramePacket {
            swapchain_id: 2, image_index: 1, width: 32, height: 16, format, data,
        };
        assert!(decode(&mut frame).is_none());
        frame.width = u32::MAX;
        assert!(decode(&mut frame).is_none());
        frame.width = 16;
        frame.data.truncate(8);
        assert!(decode(&mut frame).is_none());
    }
}
