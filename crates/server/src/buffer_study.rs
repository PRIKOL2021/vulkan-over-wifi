//! Offline analysis build only. Passive inspection of already validated
//! OpenArena requests, with no influence on how Vulkan executes them.
//! Only aggregate counts go to stderr. Tile sets never cross connections.
use ash::vk::BufferUsageFlags as Usage;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use vkremote_wire::types::{MemoryChunkDiff, Request, ResourceType};

const WIDTH: usize = 64;
const CAP: usize = (8 << 20) / WIDTH;
const MAX_BINDINGS: usize = 4096;
const GROUPS: usize = 6;
type Tile = [u8; WIDTH];

struct Binding {
    size: u64,
    usage: Usage,
    memory: Option<(u64, u64)>,
}

#[derive(Default)]
pub(super) struct Study {
    buffers: BTreeMap<u64, Binding>,
    current: HashSet<Tile>,
    last: HashSet<Tile>,
    older: HashSet<Tile>,
    frame: usize,
    raw: usize,
    draws: usize,
    chunks: usize,
    incomplete: bool,
    // Each group counts total bytes, aligned sample bytes, zero tiles,
    // recurring zero tiles, nonzero previous and nonzero two frames ago.
    totals: [[usize; 6]; GROUPS],
}

impl Study {
    fn group(&self, diff: &MemoryChunkDiff) -> usize {
        let start = diff.offset;
        let end = start.saturating_add(diff.data.len() as u64);
        let mut flags = Usage::empty();
        for b in self.buffers.values() {
            if let Some((id, base)) = b.memory {
                if id == diff.allocation_id && start < base.saturating_add(b.size) && base < end {
                    flags |= b.usage;
                }
            }
        }
        let vertex = flags.contains(Usage::VERTEX_BUFFER);
        let index = flags.contains(Usage::INDEX_BUFFER);
        let uniform = flags.contains(Usage::UNIFORM_BUFFER);
        match (vertex, index, uniform) {
            (true, false, false) => 0,
            (false, true, false) => 1,
            (false, false, true) => 2,
            (false, false, false) if flags.intersects(Usage::TRANSFER_SRC | Usage::TRANSFER_DST) => 4,
            (false, false, false) => 5,
            _ => 3,
        }
    }

    fn upload(&mut self, diff: &MemoryChunkDiff) {
        let group = self.group(diff);
        let total = &mut self.totals[group];
        total[0] += diff.data.len();
        self.chunks += 1;
        for bytes in diff.data.chunks_exact(WIDTH) {
            let block: &Tile = bytes.try_into().expect("fixed size chunk");
            if self.current.len() >= CAP {
                self.incomplete = true;
                break;
            }
            total[1] += WIDTH;
            if *block == [0; WIDTH] {
                total[2] += WIDTH;
                if self.last.contains(block) || self.older.contains(block) {
                    total[3] += WIDTH;
                }
            } else if self.last.contains(block) {
                total[4] += WIDTH;
            } else if self.older.contains(block) {
                total[5] += WIDTH;
            }
            self.current.insert(*block);
        }
    }

    fn finish(&mut self) {
        self.frame += 1;
        let mut line = format!("V100_MIX {} {} {} {} {}", self.frame, self.raw, self.draws,
                               self.chunks, u8::from(self.incomplete));
        for group in self.totals {
            for number in group {
                write!(line, " {number}").unwrap();
            }
        }
        eprintln!("{line}");
        self.raw = 0;
        self.draws = 0;
        self.chunks = 0;
        self.totals = [[0; 6]; GROUPS];
        std::mem::swap(&mut self.last, &mut self.older);
        std::mem::swap(&mut self.current, &mut self.last);
        self.current.clear();
    }

    pub(super) fn observe(&mut self, req: &Request, raw: usize) {
        self.raw += raw;
        self.walk(req, raw != 0);
    }

    fn walk(&mut self, req: &Request, measured: bool) {
        match req {
            Request::CommandBatch { commands } => {
                for part in commands {
                    self.walk(part, measured);
                }
            }
            Request::CreateBuffer { buffer_id, size, usage } => {
                if self.buffers.len() < MAX_BINDINGS {
                    self.buffers.insert(*buffer_id, Binding {
                        size: *size, usage: Usage::from_raw(*usage), memory: None
                    });
                } else {
                    self.incomplete = true;
                }
            }
            Request::BindBufferMemory { buffer_id, memory_id, offset } => {
                if let Some(buf) = self.buffers.get_mut(buffer_id) {
                    buf.memory = Some((*memory_id, *offset));
                }
            }
            Request::DestroyResource { handle_id, resource_type: ResourceType::Buffer } => {
                self.buffers.remove(handle_id);
            }
            Request::DestroyResource { handle_id, resource_type: ResourceType::DeviceMemory } => {
                for binding in self.buffers.values_mut() {
                    if binding.memory.map(|p| p.0) == Some(*handle_id) {
                        binding.memory = None;
                    }
                }
            }
            Request::QueueSubmit { dirty_memory: diffs, .. } | Request::WriteMemoryRanges { diffs }
                    if measured => {
                for diff in diffs {
                    self.upload(diff);
                }
            }
            Request::CmdDraw { .. } | Request::CmdDrawIndexed { .. }
            | Request::CmdDrawIndirect { .. } | Request::CmdDrawIndirectCount { .. }
                    if measured => self.draws += 1,
            Request::QueuePresent { .. } => self.finish(),
            _ => (),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(data: &[u8]) -> MemoryChunkDiff {
        MemoryChunkDiff { allocation_id: 3, offset: 0, data: data.to_vec() }
    }

    #[test]
    fn only_previous_frames_count_and_zeros_are_separate() {
        let mut s = Study::default();
        for _ in 0..2 {
            s.upload(&diff(&[4; 64]));
        }
        s.upload(&diff(&[0; 65]));
        assert_eq!(s.totals[5], [193,192,64,0,0,0]);
        s.finish();
        s.upload(&diff(&[4;64]));
        s.upload(&diff(&[0;64]));
        s.upload(&diff(&[5;64]));
        assert_eq!(s.totals[5], [192,192,64,64,64,0]);
        s.finish();
        s.finish();
        s.upload(&diff(&[5;64]));
        assert_eq!(s.totals[5], [64,64,0,0,0,64]);
        s.finish();
        s.upload(&diff(&[4;64]));
        assert_eq!(s.totals[5], [64,64,0,0,0,0]);
    }

    #[test]
    fn honors_resource_lifetimes_and_overlapping_roles() {
        let mut s = Study::default();
        for (i, usage) in [(1, Usage::VERTEX_BUFFER), (2, Usage::INDEX_BUFFER)] {
            s.observe(&Request::CreateBuffer { buffer_id: i, size: 512, usage: usage.as_raw() }, 0);
            s.observe(&Request::BindBufferMemory { buffer_id: i, memory_id: 3, offset: (i-1)*512 }, 0);
        }
        assert_eq!(s.group(&diff(&[1; 512])), 0);
        assert_eq!(s.group(&diff(&[1; 513])), 3);
        s.observe(&Request::DestroyResource {handle_id: 1, resource_type: ResourceType::Buffer},0);
        assert_eq!(s.group(&diff(&[1; 513])), 1);
        s.observe(&Request::DestroyResource {handle_id: 3, resource_type: ResourceType::DeviceMemory},0);
        assert_eq!(s.group(&diff(&[1; 513])), 5);
    }
}
