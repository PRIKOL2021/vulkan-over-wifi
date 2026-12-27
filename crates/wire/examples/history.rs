//! CPU-only control for the V100 lab. No Vulkan loader, game, GPU or socket.
//! Alternate the order of the two encoders. Check every reconstructed upload.
use anyhow::{ensure, Result};
use std::time::Instant;
use vkremote_wire::framing::{read_msg, write_msg_sync, DEFAULT_MAX_FRAME_SIZE};
use vkremote_wire::history::{CommandHistory, CommandWriter};
use vkremote_wire::{MemoryChunkDiff, Request};

const SIZE: usize = 384 * 1024;
const COUNT: usize = 128;

fn fill(data: &mut [u8], state: &mut u32) {
    for chunk in data.chunks_mut(4) {
        *state ^= *state << 13;
        *state ^= *state >> 17;
        *state ^= *state << 5;
        chunk.copy_from_slice(&state.to_le_bytes()[..chunk.len()]);
    }
}

async fn run(changed: usize) -> Result<()> {
    let mut stream = CommandWriter::new(false)?;
    let mut reader = CommandHistory::from_driver()?;
    let mut rng = 0x459be331;
    let mut data = vec![0; SIZE];
    fill(&mut data, &mut rng);
    let mut packets = [Vec::new(), Vec::new()];
    let mut bytes = [0usize; 2];
    let mut ns = [0u128; 2];
    for index in 0..COUNT {
        // A sliding changed span, including the no-overlap negative control.
        let start = (index * 8192) % (SIZE - changed + 1);
        fill(&mut data[start..start + changed], &mut rng);
        let upload = Request::WriteMemoryRanges {
            diffs: vec![MemoryChunkDiff {
                allocation_id: 23, offset: 0, data: data.clone(),
            }],
        };
        for step in 0..2 {
            let mode = (index + step) % 2;
            let buffer = &mut packets[mode];
            buffer.clear();
            let at = Instant::now();
            let length = if mode == 0 {
                write_msg_sync(buffer, &upload)?
            } else {
                stream.write(buffer, &upload)?
            };
            ns[mode] += at.elapsed().as_nanos();
            ensure!(buffer.len() == length);
            bytes[mode] += length;
            let mut input = buffer.as_slice();
            let restored: Request = if mode == 0 {
                read_msg(&mut input, DEFAULT_MAX_FRAME_SIZE).await?
            } else {
                let (request, info) = reader.read(&mut input).await?;
                let record = info.expect("large uploads must use history");
                ensure!(record.id == index as u32 + 1 && record.wire == length);
                request
            };
            ensure!(input.is_empty() && restored == upload, "incorrect reconstruction");
        }
    }
    let per = |i: usize| ns[i] as f64 / (COUNT as f64 * 1000.0);
    println!("{changed},{COUNT},{},{},{:.2},{:.2},{:.2}",
             bytes[0], bytes[1], 100.0 * (1.0 - bytes[1] as f64 / bytes[0] as f64),
             per(0), per(1));
    Ok(())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    println!("changed_bytes,requests,ordinary_bytes,history_bytes,saved_pct,ordinary_us,history_us");
    for n in [4096, SIZE / 4, SIZE] {
        run(n).await?;
    }
    Ok(())
}
