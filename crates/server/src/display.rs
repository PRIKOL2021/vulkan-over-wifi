//! One SSH-owned game window. By default one display may be unconfirmed.
//! An optional two-frame window overlaps video with no unsent frame queue.
mod bands;
mod flight;
mod join;
#[cfg(feature = "codec-lab")]
pub mod lab;
use anyhow::{anyhow, ensure, Result};
use flight::{Ack, Flight, Message, Stamp};
use std::io::Write;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::time::{Duration, Instant};
use vkremote_wire::{Request, Response};

#[derive(Clone)]
pub struct DisplayPipe(SyncSender<Message>);

impl DisplayPipe {
    pub fn start(quality: u8) -> Result<(Self, SyncSender<(u32, Instant)>)> {
        ensure!((1..=100).contains(&quality), "Invalid display quality");
        let count = std::env::var("V100_WIFI_BANDS").map_or(Ok(1), |v| v.parse::<u32>())?;
        let encoder = bands::Encoder::new(quality, count)?;
        let timing = std::env::var("V100_WIFI_TIMING").as_deref() == Ok("1");
        let (tx, frames) = mpsc::sync_channel(0);
        let depth = std::env::var("V100_OA_FLIGHT").map_or(Ok(1), |v| v.parse::<usize>())?;
        ensure!(matches!(depth, 1 | 2), "Display depth must be 1 or 2");
        let (ack, done) = mpsc::sync_channel(depth);
        std::thread::Builder::new()
            .name("display".into())
            .spawn(move || {
                if let Err(e) = encode_loop(frames, done, encoder, std::io::stdout(), timing, depth) {
                    tracing::warn!("Display ended: {e}");
                }
            })?;
        Ok((Self(tx), ack))
    }

    pub(crate) fn flush_if_needed(&self, request: &Request) -> Result<()> {
        if needs_drain(request) {
            // Hand-off alone is insufficient with a second image in flight.
            let (finished, checked) = mpsc::sync_channel(1);
            tokio::task::block_in_place(|| -> Result<()> {
                self.0.send(Message::Drain(finished))
                    .map_err(|_| anyhow!("Display client disconnected"))?;
                checked.recv_timeout(Duration::from_secs(12))?;
                Ok(())
            })?;
        }
        Ok(())
    }

    pub(crate) fn dispatch(&self, response: &mut Response) -> Result<()> {
        if let Response::QueuePresentResult { result: 0, frame } = response {
            if let Some(pixels) = frame.take() {
                let item = Message::Image(pixels, Instant::now());
                tokio::task::block_in_place(|| self.0.send(item))
                    .map_err(|_| anyhow!("Display client disconnected"))?;
            }
        }
        Ok(())
    }
}

fn needs_drain(req: &Request) -> bool {
    match req {
        Request::QueueWaitIdle { .. }
        | Request::DeviceWaitIdle { .. }
        | Request::DestroySwapchain { .. } => true,
        Request::CommandBatch { commands } => commands.iter().any(needs_drain),
        _ => false,
    }
}

fn encode_loop(
    frames: Receiver<Message>,
    done: Receiver<Ack>,
    mut encoder: bands::Encoder,
    mut writer: impl Write,
    timing: bool,
    depth: usize,
) -> Result<()> {
    let mut seq = 0u32;
    #[cfg(feature = "codec-lab")]
    let mut study = lab::Study::from_env()?;
    #[cfg(feature = "codec-lab")]
    let mut additional = lab::Live::from_env()?;
    let mut flight = Flight::new(done, depth, timing)?;
    while let Some((frame, submitted)) = flight.next(&frames)? {
        let start = Instant::now();
        let (width, height) = (frame.width, frame.height);
        #[cfg(feature = "codec-lab")]
        study.observe(seq.wrapping_add(1), &frame)?;
        #[cfg(not(feature = "codec-lab"))]
        encoder.encode(frame)?;
        #[cfg(feature = "codec-lab")]
        if let Some(video) = &mut additional {
            video.encode(frame)?;
        } else {
            encoder.encode(frame)?;
        }
        let encoded = Instant::now();
        seq = seq.wrapping_add(1);
        #[cfg(not(feature = "codec-lab"))]
        encoder.write(&mut writer, seq, width, height)?;
        #[cfg(feature = "codec-lab")]
        if let Some(video) = &additional {
            video.write(&mut writer, seq)?;
        } else {
            encoder.write(&mut writer, seq, width, height)?;
        }
        let written = Instant::now();
        flight.sent(Stamp { seq, submitted, start, encoded, written })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use vkremote_wire::{Format, FramePacket};

    pub(super) fn test_frame() -> FramePacket {
        FramePacket {
            swapchain_id: 7,
            image_index: 0,
            width: 16,
            height: 16,
            format: Format::B8G8R8A8Unorm,
            data: [64, 128, 192, 255].repeat(256),
        }
    }

    #[test]
    fn display_requires_ordered_acknowledgements() {
        for ack in [1, 2] {
            let (send, frames) = mpsc::channel();
            let (confirm, done) = mpsc::channel();
            send.send(Message::Image(test_frame(), Instant::now())).unwrap();
            let (signal, completed) = mpsc::sync_channel(1);
            send.send(Message::Drain(signal)).unwrap();
            drop(send);
            confirm.send((ack, Instant::now() + Duration::from_secs(2))).unwrap();
            let mut out = vec![];
            let encoder = bands::Encoder::new(88, 1).unwrap();
            assert_eq!(
                encode_loop(frames, done, encoder, &mut out, false, 1).is_ok(),
                ack == 1
            );
            assert_eq!(completed.try_recv().is_ok(), ack == 1);
            assert_eq!(&out[..4], b"OA01");
            assert_eq!(&out[20..22], &[0xff, 0xd8]);
            assert_eq!(&out[out.len() - 2..], &[0xff, 0xd9]);
        }
    }

    #[test]
    fn display_drain_includes_batched_swapchain_teardown() {
        assert!(needs_drain(&Request::CommandBatch {
            commands: vec![Request::DestroySwapchain { swapchain_id: 1 }],
        }));
        assert!(!needs_drain(&Request::GetDeviceSnapshot));
    }
}
