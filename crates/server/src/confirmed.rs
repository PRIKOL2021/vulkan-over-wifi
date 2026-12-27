//! Optional single-session transport for OpenArena. A successful present
//! alone proves nothing about a fence. Ask Vulkan, without blocking, after
//! the display frame was detached. Offer a reply for one exact *next*
//! request, never for a batch, a reset, or any request following a miss.
use crate::SessionHandler;
use std::time::Instant;
use vkremote_wire::framing::write_msg_sync;
use vkremote_wire::types::{Request, Response};

const TAG: u32 = 1 << 30;

#[derive(Default)]
pub(super) struct Exchanges {
    paired: bool,
    trace: bool,
    template: Option<(bool, u64)>,
    frame: u64,
    calls: u64,
    waits: u64,
    active_us: u64,
}

impl Exchanges {
    pub fn new(video: bool, fence_report: bool) -> Option<Self> {
        if !video || fence_report {
            return None;
        }
        let paired = match std::env::var("V100_OA_CONFIRM").as_deref() {
            Ok("1") => true,
            Ok("0") => false,
            _ => return None,
        };
        let trace = std::env::var("V100_WIFI_TIMING").as_deref() == Ok("1");
        (paired || trace).then(|| Self {
            paired,
            trace,
            ..Default::default()
        })
    }

    pub fn incoming(&mut self, req: &Request) {
        self.calls += 1;
        if let Request::WaitForFences {
            fence_ids,
            wait_all,
            timeout_ns,
        } = req
        {
            self.waits += 1;
            if fence_ids.len() == 1 {
                self.template = Some((*wait_all, *timeout_ns));
            }
        }
    }

    pub fn reply(
        &mut self,
        session: &SessionHandler,
        resp: &Response,
        start: Instant,
    ) -> anyhow::Result<Option<Vec<u8>>> {
        if !matches!(
            resp,
            Response::QueuePresentResult {
                result: 0,
                frame: None
            }
        ) {
            self.active_us += start.elapsed().as_micros() as u64;
            return Ok(None);
        }
        let mut keys = 0;
        let mut packet = None;
        if let (true, Some(template)) = (self.paired, self.template) {
            let mut snapshot = resp.clone();
            session.report_completed_fences(&mut snapshot);
            if let Response::PresentedWithFences { mut completed } = snapshot {
                completed.sort_unstable();
                keys = completed.len();
                packet = Some(bundle(resp, template, &completed)?);
            }
        }
        let present_us = start.elapsed().as_micros() as u64;
        self.frame += 1;
        if self.trace {
            eprintln!(
                "V100_NET {} {} {} {} {} {}",
                self.frame,
                self.calls,
                self.waits,
                keys,
                self.active_us + present_us,
                present_us
            );
        }
        self.calls = 0;
        self.waits = 0;
        self.active_us = 0;
        Ok(packet)
    }
}

fn bundle(
    present: &Response,
    (wait_all, timeout_ns): (bool, u64),
    completed: &[u64],
) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!((1..=32).contains(&completed.len()));
    let mut out = b"\0\0\0\0VW01".to_vec();
    write_msg_sync(&mut out, present)?;
    // Exactly the same response as a successful VulkanSession::WaitForFences.
    write_msg_sync(&mut out, &Response::Success)?;
    for &id in completed {
        write_msg_sync(
            &mut out,
            &Request::WaitForFences {
                fence_ids: vec![id],
                wait_all,
                timeout_ns,
            },
        )?;
    }
    let size = (out.len() - 4) as u32;
    anyhow::ensure!(size <= 2048);
    out[..4].copy_from_slice(&(TAG | size).to_le_bytes());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vkremote_wire::framing::read_msg_sync;

    #[test]
    fn exact_single_fence_bytes_and_bounds() {
        let reply = Response::QueuePresentResult {
            result: 0,
            frame: None,
        };
        assert!(bundle(&reply, (true, 0), &[]).is_err());
        assert!(bundle(&reply, (true, 0), &[1; 33]).is_err());
        let ids = [1, 128, 4096, u64::MAX];
        let bytes = bundle(&reply, (false, u64::MAX), &ids).unwrap();
        assert_eq!(
            u32::from_le_bytes(bytes[..4].try_into().unwrap()),
            TAG | (bytes.len() - 4) as u32
        );
        assert_eq!(&bytes[4..8], b"VW01");
        let mut data = &bytes[8..];
        assert_eq!(read_msg_sync::<_, Response>(&mut data, 64).unwrap(), reply);
        assert_eq!(
            read_msg_sync::<_, Response>(&mut data, 64).unwrap(),
            Response::Success
        );
        for id in ids {
            let expected = Request::WaitForFences {
                fence_ids: vec![id],
                wait_all: false,
                timeout_ns: u64::MAX,
            };
            assert_eq!(
                read_msg_sync::<_, Request>(&mut data, 64).unwrap(),
                expected
            );
        }
        assert!(data.is_empty());
    }

    #[test]
    #[ignore = "requires a physical Vulkan GPU"]
    fn offer_only_proven_completion_on_gpu() {
        use crate::{VulkanEngine, VulkanSession};
        use vkremote_wire::types::ResourceType;
        let engine = VulkanEngine::new(None).unwrap();
        let mut session = SessionHandler::Vulkan(VulkanSession::new(engine));
        let mut state = Exchanges {
            paired: true,
            ..Default::default()
        };
        let shown = Response::QueuePresentResult {
            result: 0,
            frame: None,
        };
        let ok = |session: &mut SessionHandler, req| {
            assert_eq!(session.handle_request(req), Response::Success);
        };
        ok(
            &mut session,
            Request::CreateDevice {
                device_id: 1,
                queue_id: 2,
            },
        );
        ok(
            &mut session,
            Request::CreateFence {
                fence_id: 7,
                signaled: false,
            },
        );
        ok(
            &mut session,
            Request::CreateFence {
                fence_id: 8,
                signaled: true,
            },
        );
        assert!(state
            .reply(&session, &shown, Instant::now())
            .unwrap()
            .is_none());
        state.incoming(&Request::WaitForFences {
            fence_ids: vec![8],
            wait_all: false,
            timeout_ns: 150,
        });
        let bad = Response::QueuePresentResult {
            result: -4,
            frame: None,
        };
        assert!(state
            .reply(&session, &bad, Instant::now())
            .unwrap()
            .is_none());
        assert_eq!(
            state
                .reply(&session, &shown, Instant::now())
                .unwrap()
                .unwrap(),
            bundle(&shown, (false, 150), &[8]).unwrap()
        );
        ok(&mut session, Request::ResetFences { fence_ids: vec![8] });
        assert!(state
            .reply(&session, &shown, Instant::now())
            .unwrap()
            .is_none());
        for handle_id in [7, 8] {
            ok(
                &mut session,
                Request::DestroyResource {
                    handle_id,
                    resource_type: ResourceType::Fence,
                },
            );
        }
        assert!(state
            .reply(&session, &shown, Instant::now())
            .unwrap()
            .is_none());
    }

    #[test]
    fn no_template_from_batch_or_multiple_fences() {
        let mut state = Exchanges::default();
        let wait = Request::WaitForFences {
            fence_ids: vec![7],
            wait_all: true,
            timeout_ns: 22,
        };
        state.incoming(&Request::CommandBatch {
            commands: vec![wait.clone()],
        });
        state.incoming(&Request::WaitForFences {
            fence_ids: vec![8, 7],
            wait_all: true,
            timeout_ns: 12,
        });
        assert!(state.template.is_none());
        state.incoming(&wait);
        assert_eq!(state.template, Some((true, 22)));
        assert_eq!((state.calls, state.waits), (3, 2));
    }
}
