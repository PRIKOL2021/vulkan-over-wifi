//! Windows receiver. stdin = SSH video, stdout = binary ACK only.
//! A single bounded numeric summary on stderr is read after the game exits.
mod frame;
#[cfg(windows)]
mod window;

use frame::Sample;
use std::{collections::VecDeque, io, time::Duration};

const KEEP: usize = 4096;

#[derive(Default)]
struct Stats {
    bytes: u64,
    shown: u64,
    missed: u64,
    unpack: Duration,
    draw: Duration,
    times: VecDeque<u64>,
}

impl Stats {
    fn record(&mut self, s: Sample) {
        self.bytes += s.bytes as u64;
        self.unpack += s.unpack;
        self.draw += s.draw;
        if let Some(t) = s.ready {
            self.shown += 1;
            if self.times.len() == KEEP {
                self.times.pop_front();
            }
            self.times.push_back(t.as_micros() as u64);
        } else {
            self.missed += 1;
        }
    }

    #[cfg(windows)]
    fn report(&self) {
        eprintln!(
            r#"{{"version":1,"frames":{},"missed":{},"video_bytes":{},"decode_ns":{},"blit_ns":{},"ready_us":{:?}}}"#,
            self.shown,
            self.missed,
            self.bytes,
            self.unpack.as_nanos(),
            self.draw.as_nanos(),
            self.times
        );
    }
}

#[cfg(windows)]
fn show(pid: u32) -> io::Result<()> {
    use std::sync::mpsc::{sync_channel, RecvTimeoutError};
    let game = window::Game::open(pid)?;
    let (tx, rx) = sync_channel(16);
    let worker = std::thread::Builder::new()
        .name("video".into())
        .spawn(move || {
            let mut target = window::Window::new(pid);
            frame::receive(
                io::stdin().lock(),
                io::stdout(),
                |size, pixels| target.blit(size, pixels),
                |s| tx.send(s).map_err(|_| io::ErrorKind::BrokenPipe.into()),
            )
        })?;
    let mut stats = Stats::default();
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(sample) => stats.record(sample),
            Err(RecvTimeoutError::Disconnected) => {
                let result = worker
                    .join()
                    .map_err(|_| io::Error::other("receiver thread failed"))?;
                if game.running()? {
                    return result;
                }
                break;
            }
            Err(RecvTimeoutError::Timeout) => {
                if !game.running()? {
                    break;
                }
            }
        }
    }
    // A normal swapchain drain completes before the game can exit. At this
    // point no frame remains to be ACKed. The worker may be parked in a
    // blocking stdin read, which is released by Windows at process exit.
    stats.report();
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode] if mode == "--version" => {
            println!("v100-receiver {} OA01", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        #[cfg(windows)]
        [mode, pid] if mode == "--pid" => {
            let id = pid
                .parse::<u32>()
                .ok()
                .filter(|v| *v != 0)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "invalid pid"))?;
            show(id)
        }
        #[cfg(not(windows))]
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "Windows required",
        )),
        #[cfg(windows)]
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "expected --pid GAME_PID",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_telemetry() {
        let mut stats = Stats::default();
        for n in 0..=KEEP {
            stats.record(Sample {
                bytes: 80,
                unpack: Duration::from_micros(20),
                draw: Duration::from_micros(30),
                ready: Some(Duration::from_micros(n as u64)),
            });
        }
        stats.record(Sample {
            bytes: 80,
            unpack: Duration::ZERO,
            draw: Duration::ZERO,
            ready: None,
        });
        assert_eq!(stats.shown, KEEP as u64 + 1);
        assert_eq!(stats.missed, 1);
        assert_eq!(stats.times.len(), KEEP);
        assert_eq!(stats.times.front(), Some(&1));
        assert_eq!(stats.times.back(), Some(&(KEEP as u64)));
    }
}
