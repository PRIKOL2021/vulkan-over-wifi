use super::*;
use crate::{history::CommandHistory, MemoryChunkDiff};

fn upload(n: usize, delta: u8) -> Request {
    let mut random = 0x9021_3311u32;
    let mut data = Vec::with_capacity(n);
    for _ in 0..n {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        data.push(random as u8);
    }
    data[n / 3] ^= delta;
    Request::QueueSubmit {
        queue_id: 3,
        command_buffer_ids: vec![5, 6],
        fence_id: Some(23),
        dirty_memory: vec![MemoryChunkDiff { allocation_id: 9, offset: 1024, data }],
    }
}

fn encode(writer: &mut CommandWriter, req: &Request) -> Vec<u8> {
    let mut data = vec![];
    let size = writer.write(&mut data, req).unwrap();
    assert_eq!(size, data.len());
    data
}

fn wait() -> Request {
    Request::WaitForFences { fence_ids: vec![23], wait_all: true, timeout_ns: 600_000 }
}

#[tokio::test]
async fn deferred_uploads_are_batched_before_the_empty_submit() {
    let Request::QueueSubmit { dirty_memory, .. } = upload(65_536, 3) else { unreachable!() };
    let ranges = Request::WriteMemoryRanges { diffs: dirty_memory };
    let submit = Request::QueueSubmit {
        queue_id: 1, command_buffer_ids: vec![18], fence_id: Some(23), dirty_memory: Vec::new(),
    };
    let mut sender = CommandWriter::new(true).unwrap();
    let mut peer = CommandHistory::from_driver().unwrap();
    let batch = Request::CommandBatch { commands: vec![ranges.clone(), submit, wait()] };
    // At level -4 the fast match finder can skip a shifted pattern when
    // the batch prefix changes. Always verify the bytes across both layouts;
    // check the size reduction on the repeated batch with identical alignment.
    for (i, request) in [ranges, batch.clone(), batch].into_iter().enumerate() {
        let data = encode(&mut sender, &request);
        assert_eq!(&data[4..8], b"VCZ3");
        let (actual, receipt) = peer.read::<_, Request>(&mut &data[..]).await.unwrap();
        assert_eq!(actual, request);
        assert_eq!(receipt.unwrap().id, i as u32 + 1);
        if i == 2 {
            assert!(data.len() < 1024, "repeated batch size {}", data.len());
        }
    }
}

#[tokio::test]
async fn driver_shares_data_across_real_submissions_with_changing_bytes() {
    let mut writer = CommandWriter::new(true).unwrap();
    let mut reader = CommandHistory::from_driver().unwrap();
    let mut sizes = vec![];
    for (i, request) in [
        upload(180_000, 1),
        wait(),
        Request::CommandBatch { commands: vec![wait(), upload(180_000, 5)] },
        upload(180_000, 7),
    ].into_iter().enumerate() {
        let data = encode(&mut writer, &request);
        let mut buf = &data[..];
        let (actual, receipt) = reader.read::<_, Request>(&mut buf).await.unwrap();
        assert_eq!(actual, request);
        assert!(buf.is_empty());
        if i == 1 {
            assert!(receipt.is_none());
        } else {
            let r = receipt.unwrap();
            assert_eq!(r.wire, data.len());
            assert_eq!(r.raw, postcard::to_allocvec(&request).unwrap().len());
            assert_eq!(r.original, 0);
            assert!(r.driver_pack_us.is_some());
            assert_eq!(r.id as usize, sizes.len() + 1);
            sizes.push(r.wire);
        }
    }
    assert!(sizes[0] > 180_000); // Incompressible first packet is still sent.
    assert!(sizes[1] < sizes[0] / 8 && sizes[2] < sizes[0] / 8);
}

#[test]
fn small_oversized_and_control_requests_retain_the_exact_cold_format() {
    let mut writer = CommandWriter::new(false).unwrap();
    for req in [upload(40, 0), wait(), upload(MAX_RAW, 0),
                Request::CommandBatch { commands: vec![wait(); 1000] }] {
        let mut expected = vec![];
        write_msg_sync(&mut expected, &req).unwrap();
        assert_eq!(encode(&mut writer, &req), expected);
        assert_eq!(writer.seq, 0);
    }
}

#[tokio::test]
async fn different_sessions_and_versions_cannot_share_offsets() {
    let packet = upload(12_000, 8);
    let mut writer = CommandWriter::new(false).unwrap();
    let first = encode(&mut writer, &packet);
    assert_eq!(&first[12..16], &[0; 4]);
    let second = encode(&mut writer, &packet);
    assert_eq!(encode(&mut CommandWriter::new(false).unwrap(), &packet), first);
    let mut plain = CommandHistory::new().unwrap();
    assert!(plain.read::<_, Request>(&mut &first[..]).await.is_err());
    let mut broken = vec![second, first[..first.len() - 3].to_vec(), vec![0, 0, 0, 192]];
    for offset in [4, 8, 12, 16, 20, 28] {
        let mut bad = first.clone();
        bad[offset] ^= 2;
        broken.push(bad);
    }
    for bad in broken {
        let mut reader = CommandHistory::from_driver().unwrap();
        assert!(reader.read::<_, Request>(&mut &bad[..]).await.is_err());
        assert!(reader.read::<_, Request>(&mut &first[..]).await.is_err());
    }
}

#[test]
fn a_partial_socket_write_cannot_reuse_the_dictionary() {
    let mut writer = CommandWriter::new(false).unwrap();
    let mut short = [0u8; 45];
    assert!(writer.write(&mut &mut short[..], &upload(5000, 1)).is_err());
    assert!(writer.write(&mut vec![], &wait()).is_err());
}

#[tokio::test]
async fn repeated_rolling_window_is_lossless_across_more_than_eight_mib() {
    let mut writer = CommandWriter::new(false).unwrap();
    let mut reader = CommandHistory::from_driver().unwrap();
    for seq in 0..48u8 {
        let req = upload(220_000 + 17 * seq as usize, seq);
        let data = encode(&mut writer, &req);
        let (r, receipt) = reader.read::<_, Request>(&mut &data[..]).await.unwrap();
        assert_eq!(r, req);
        assert_eq!(receipt.unwrap().id, seq as u32 + 1);
    }
}
