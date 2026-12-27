use super::*;

fn list(from: u64, count: u64) -> Request {
    Request::CommandBatch {
        commands: (from..from + count)
            .map(|buffer_id| Request::BeginCommandBuffer { buffer_id })
            .collect(),
    }
}

#[test]
fn bounded_and_opt_in() {
    for s in [None, Some(""), Some("0"), Some("8193"), Some("-1"), Some("1200")] {
        assert_eq!(batch_limit(s), 512);
    }
    for n in [512, 1024, 2048, 4096, 8192] {
        assert_eq!(batch_limit(Some(&n.to_string())), n);
    }
}

#[derive(Default)]
struct Log {
    packets: Mutex<Vec<usize>>,
    received: AtomicU64,
}

impl Transport for Log {
    fn roundtrip(&self, req: &Request) -> Result<Response, ProtocolError> {
        let Request::CommandBatch { commands } = req else {
            panic!("expected batch")
        };
        assert!(!commands.is_empty());
        self.packets.lock().unwrap().push(commands.len());
        for (i, request) in commands.iter().enumerate() {
            match request {
                Request::BeginCommandBuffer { buffer_id } => {
                    assert_eq!(*buffer_id, self.received.fetch_add(1, Ordering::Relaxed))
                }
                Request::WaitForFences { .. } => {
                    assert_eq!(i + 1, commands.len());
                    return Ok(Response::WaitResult {
                        success: false,
                        timeout: true,
                    });
                }
                _ => panic!("unexpected command or nested batch"),
            }
        }
        Ok(Response::Success)
    }
}

fn wait() -> Request {
    Request::WaitForFences {
        fence_ids: vec![11],
        wait_all: true,
        timeout_ns: 150,
    }
}

#[test]
fn joins_ordered_draws_without_acknowledging_a_fence_early() {
    for (limit, sizes) in [(512, vec![512, 2, 512]), (4096, vec![1026])] {
        let output = Log::default();
        let pending = vec![
            list(0, 490),
            Request::BeginCommandBuffer { buffer_id: 490 },
            list(491, 534),
        ];
        let response = send_batches(&output, pending, Some(wait()), limit).unwrap();
        assert!(matches!(
            response,
            Response::WaitResult {
                success: false,
                timeout: true
            }
        ));
        assert_eq!(output.received.load(Ordering::Relaxed), 1025);
        assert_eq!(*output.packets.lock().unwrap(), sizes);
    }
}

#[test]
fn exact_and_partial_batches_with_and_without_sync() {
    for count in [0, 1, 511, 512, 513, 8191, 8192, 8193, 17000] {
        for limit in [512, 2048, 8192] {
            for sync in [false, true] {
                let output = Log::default();
                let reply = send_batches(&output, vec![list(0, count)], sync.then(wait), limit)
                    .unwrap();
                assert_eq!(matches!(reply, Response::WaitResult { .. }), sync);
                assert_eq!(output.received.load(Ordering::Relaxed), count);
                let packets = output.packets.lock().unwrap();
                assert_eq!(packets.len(), (count as usize + sync as usize).div_ceil(limit));
                assert!(packets.iter().all(|n| *n <= limit));
            }
        }
    }
}

#[test]
fn do_not_send_sync_if_prior_packet_failed() {
    let output = MockTransport::new(|r| {
        let Request::CommandBatch { commands } = r else {
            panic!("unexpected sync")
        };
        assert!(!commands.iter().any(|r| matches!(r, Request::WaitForFences { .. })));
        Err(std::io::Error::from(std::io::ErrorKind::BrokenPipe).into())
    });
    let r = send_batches(&output, vec![list(0, 1100)], Some(wait()), 512);
    assert!(matches!(r, Err(ProtocolError::Io(_))));
}

#[test]
fn moving_uploads_keeps_their_original_storage() {
    let bytes = vec![6; 2 * 1024 * 1024];
    let ptr = bytes.as_ptr() as usize;
    let output = MockTransport::new(move |r| {
        let Request::CommandBatch { commands } = r else {
            panic!("expected batch")
        };
        let Request::WriteMemoryRanges { diffs } = &commands[1] else {
            panic!("missing upload")
        };
        assert_eq!(ptr, diffs[0].data.as_ptr() as usize);
        assert_eq!(diffs[0].data.len(), 2 * 1024 * 1024);
        Ok(Response::Success)
    });
    let pending = vec![
        list(0, 1),
        Request::WriteMemoryRanges {
            diffs: vec![MemoryChunkDiff {
                allocation_id: 1,
                offset: 0,
                data: bytes,
            }],
        },
    ];
    send_batches(&output, pending, Some(wait()), 4096).unwrap();
}
