//! Bound only the number of unconfirmed displays, never the number of Vulkan
//! fences. Pixels stay ordered. The encoder flushes every frame immediately.
use anyhow::{anyhow, ensure, Result};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};
use vkremote_wire::FramePacket;

const LIMIT: Duration = Duration::from_secs(10);

pub(super) enum Message {
    Image(FramePacket, Instant),
    Drain(SyncSender<()>),
}

// Stamped by the SSH input reader, even if the encoder is still busy writing.
pub(super) type Ack = (u32, Instant);

pub(super) struct Stamp {
    pub seq: u32,
    pub submitted: Instant,
    pub start: Instant,
    pub encoded: Instant,
    pub written: Instant,
}

pub(super) struct Flight {
    done: Receiver<Ack>,
    depth: usize,
    timing: bool,
    epoch: Instant,
    pending: VecDeque<Stamp>,
    samples: Vec<u8>,
}

impl Flight {
    pub fn new(done: Receiver<Ack>, depth: usize, timing: bool) -> Result<Self> {
        ensure!(matches!(depth, 1 | 2), "Display depth must be 1 or 2");
        Ok(Self {
            done,
            depth,
            timing,
            epoch: Instant::now(),
            pending: VecDeque::with_capacity(depth),
            samples: Vec::new(),
        })
    }

    pub fn sent(&mut self, frame: Stamp) -> Result<()> {
        self.pending.push_back(frame);
        if self.pending.len() >= self.depth {
            self.receive_one()?;
        }
        Ok(())
    }

    fn receive_one(&mut self) -> Result<()> {
        let f = self.pending.front().ok_or_else(|| anyhow!("No pending frame"))?;
        let (seq, at) = self.done.recv_timeout(LIMIT.saturating_sub(f.written.elapsed()))?;
        ensure!(seq == f.seq && at >= f.encoded, "Invalid display acknowledgement");
        ensure!(at.saturating_duration_since(f.written) <= LIMIT, "Display ACK timed out");
        if self.timing {
            // The input thread may be scheduled before the last write syscall returns.
            let after_write = at.saturating_duration_since(f.written);
            writeln!(
                self.samples,
                "V100_TIME {} {} {} {} {}",
                seq,
                (f.start - f.submitted).as_micros(),
                (f.encoded - f.start).as_micros(),
                (f.written - f.encoded).as_micros(),
                after_write.as_micros()
            )?;
            writeln!(
                self.samples,
                "V100_FLOW {} {} {} {} {}",
                seq,
                self.depth,
                (f.start - self.epoch).as_micros(),
                (f.written - self.epoch).as_micros(),
                (at - self.epoch).as_micros(),
            )?;
            if seq.is_multiple_of(64) {
                self.flush()?;
            }
        }
        self.pending.pop_front();
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if !self.samples.is_empty() {
            std::io::stderr().write_all(&self.samples)?;
            self.samples.clear();
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<()> {
        while !self.pending.is_empty() {
            self.receive_one()?;
        }
        self.flush()
    }

    pub fn next(&mut self, frames: &Receiver<Message>) -> Result<Option<(FramePacket, Instant)>> {
        loop {
            let item = if let Some(first) = self.pending.front() {
                match frames.recv_timeout(LIMIT.saturating_sub(first.written.elapsed())) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Disconnected) => None,
                    Err(RecvTimeoutError::Timeout) => {
                        self.receive_one()?;
                        continue;
                    }
                }
            } else {
                frames.recv().ok()
            };
            match item {
                Some(Message::Image(frame, submitted)) => return Ok(Some((frame, submitted))),
                Some(Message::Drain(finished)) => {
                    self.drain()?;
                    finished.send(()).map_err(|_| anyhow!("Display drain abandoned"))?;
                }
                None => {
                    self.drain()?;
                    return Ok(None);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn stamp(seq: u32) -> Stamp {
        let t = Instant::now();
        Stamp { seq, submitted: t, start: t, encoded: t, written: t }
    }

    #[test]
    fn only_a_bounded_window_is_allowed() {
        for n in [0, 3, 10, usize::MAX] {
            assert!(Flight::new(mpsc::channel().1, n, false).is_err());
        }
    }

    #[test]
    fn two_frames_are_sent_before_the_first_ack_is_required() {
        let (ack, done) = mpsc::channel();
        let mut f = Flight::new(done, 2, true).unwrap();
        f.sent(stamp(1)).unwrap();
        assert_eq!(f.pending.len(), 1);
        let second = stamp(2);
        ack.send((1, Instant::now())).unwrap();
        f.sent(second).unwrap();
        assert_eq!(f.pending.front().unwrap().seq, 2);
        assert!(std::str::from_utf8(&f.samples).unwrap().contains("V100_FLOW 1 2 "));
        ack.send((2, Instant::now())).unwrap();
        f.receive_one().unwrap();
        assert!(f.pending.is_empty());
    }

    #[test]
    fn confirmation_received_early_is_not_retimed_by_later_frame() {
        let (ack, done) = mpsc::channel();
        let mut f = Flight::new(done, 2, true).unwrap();
        let one = stamp(1);
        let written = one.written;
        ack.send((1, written)).unwrap();
        f.sent(one).unwrap();
        f.sent(stamp(2)).unwrap();
        assert!(std::str::from_utf8(&f.samples).unwrap().starts_with("V100_TIME 1 0 0 0 0\n"));
    }

    #[test]
    fn drain_on_disconnect_or_wrong_id_never_signals_success() {
        for reply in [None, Some(0), Some(2)] {
            let (ack, done) = mpsc::channel();
            let mut f = Flight::new(done, 2, false).unwrap();
            f.sent(stamp(1)).unwrap();
            if let Some(id) = reply { ack.send((id, Instant::now())).unwrap(); }
            drop(ack);
            let (producer, input) = mpsc::channel();
            let (signal, completed) = mpsc::sync_channel(1);
            producer.send(Message::Drain(signal)).unwrap();
            drop(producer);
            assert!(f.next(&input).is_err());
            assert!(completed.try_recv().is_err());
        }
    }

    #[test]
    fn single_frame_at_end_needs_no_padding_or_lookahead() {
        let (ack, done) = mpsc::channel();
        let mut f = Flight::new(done, 2, false).unwrap();
        f.sent(stamp(1)).unwrap();
        ack.send((1, Instant::now())).unwrap();
        let (producer, input) = mpsc::channel();
        let (signal, completed) = mpsc::sync_channel(1);
        producer.send(Message::Drain(signal)).unwrap();
        drop(producer);
        assert!(f.next(&input).unwrap().is_none());
        completed.try_recv().unwrap();
        assert!(f.pending.is_empty());
    }

    #[test]
    fn stale_ack_and_timeout_are_errors() {
        for delta in [0, 12] {
            let (ack, done) = mpsc::channel();
            let mut f = Flight::new(done, 1, false).unwrap();
            let sent = stamp(1);
            let at = if delta == 0 { sent.encoded - Duration::from_secs(1) }
                     else { sent.written + Duration::from_secs(delta) };
            ack.send((1, at)).unwrap();
            assert!(f.sent(sent).is_err());
        }
    }
}
