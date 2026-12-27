pub mod engine;
pub mod display;
pub mod session;
mod viewport;
mod resolve;
mod confirmed;
#[cfg(feature = "buffer-study")]
mod buffer_study;

use anyhow::{Context, Result};
#[cfg(unix)]
use std::os::unix::io::AsRawFd;
use std::sync::Arc;
use tokio::net::{TcpListener, TcpStream};
use tokio::io::AsyncWriteExt;
use tracing::{error, info, warn};
use vkremote_wire::framing::{read_msg, server_handshake, write_msg, DEFAULT_MAX_FRAME_SIZE};
use vkremote_wire::types::{Request, Response};

pub use engine::{Engine, MockEngine, VulkanEngine};
pub use session::{MockSession, SessionHandler, VulkanSession};

#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub token: String,
    pub gpu_index: Option<usize>,
    pub force_mock: bool,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            token: String::new(),
            gpu_index: None,
            force_mock: false,
        }
    }
}

/// Run server with basic parameters
pub async fn run_server(
    listener: TcpListener,
    token: String,
    gpu_index: Option<usize>,
) -> Result<()> {
    let config = ServerConfig {
        token,
        gpu_index,
        force_mock: false,
    };
    run_server_with_config(listener, config).await
}

/// Run server with full configuration
pub async fn run_server_with_config(listener: TcpListener, config: ServerConfig) -> Result<()> {
    let engine = Engine::new(config.gpu_index, config.force_mock)?;
    serve_engine(listener, config.token, engine).await
}

/// Serve an already validated physical device without a second enumeration.
pub async fn serve_engine(listener: TcpListener, token: String, engine: Engine) -> Result<()> {
    serve_with_display(listener, token, engine, None).await
}

pub async fn serve_with_display(
    listener: TcpListener, token: String, engine: Engine, video: Option<display::DisplayPipe>,
) -> Result<()> {
    let local_addr = listener.local_addr()?;
    anyhow::ensure!(local_addr.ip().is_loopback() && !token.is_empty(),
                    "A loopback listener and session token are required");
    info!("vkremote-server listening on {}", local_addr);

    let token = Arc::new(token);

    loop {
        match listener.accept().await {
            Ok((socket, peer_addr)) => {
                info!("Accepted connection from {}", peer_addr);
                let conn_token = token.clone();
                let conn_engine = engine.clone();
                let conn_video = video.clone();

                tokio::spawn(async move {
                    if let Err(e) = serve_connection(socket, conn_token, conn_engine, conn_video).await {
                        warn!("Connection from {} closed with error: {:#}", peer_addr, e);
                    } else {
                        info!("Connection from {} closed cleanly", peer_addr);
                    }
                });
            }
            Err(e) => {
                error!("Failed to accept incoming connection: {:#}", e);
            }
        }
    }
}

/// Handle a single client connection session
/// Per-connection request timing, reported every 5 s when `VKREMOTE_PERF=1`.
struct ServerPerf {
    names: std::collections::HashMap<std::mem::Discriminant<Request>, String>,
    stats: std::collections::HashMap<String, (u64, u64, u64)>, // count, handle_us, write_us
    started: std::time::Instant,
}

impl ServerPerf {
    fn new() -> Self {
        Self {
            names: Default::default(),
            stats: Default::default(),
            started: std::time::Instant::now(),
        }
    }

    fn record(&mut self, name: String, handle_us: u64, write_us: u64) {
        let s = self.stats.entry(name).or_default();
        s.0 += 1;
        s.1 += handle_us;
        s.2 += write_us;
        let elapsed = self.started.elapsed();
        if elapsed.as_secs() < 5 {
            return;
        }
        let secs = elapsed.as_secs_f64();
        let (mut handle, mut write, mut count) = (0u64, 0u64, 0u64);
        let mut rows: Vec<_> = self.stats.drain().collect();
        for (_, s) in &rows {
            count += s.0;
            handle += s.1;
            write += s.2;
        }
        rows.sort_by(|a, b| (b.1 .1 + b.1 .2).cmp(&(a.1 .1 + a.1 .2)));
        let top: Vec<String> = rows
            .iter()
            .take(6)
            .map(|(n, s)| {
                format!(
                    "{}x{}={:.0}+{:.0}ms",
                    n,
                    s.0,
                    s.1 as f64 / 1000.0,
                    s.2 as f64 / 1000.0
                )
            })
            .collect();
        eprintln!(
            "[vkremote-server-perf] window={:.1}s reqs={} ({:.0}/s) handle={:.0}ms ({:.0}%) write={:.0}ms ({:.0}%) | top(handle+write): {}",
            secs,
            count,
            count as f64 / secs,
            handle as f64 / 1000.0,
            handle as f64 / secs / 1e4, // µs over the window, as % of wall time
            write as f64 / 1000.0,
            write as f64 / secs / 1e4,
            top.join(" ")
        );
        self.started = std::time::Instant::now();
    }
}

pub async fn handle_connection(
    stream: TcpStream,
    token: Arc<String>,
    engine: Engine,
) -> Result<()> {
    serve_connection(stream, token, engine, None).await
}

async fn serve_connection(
    mut stream: TcpStream,
    token: Arc<String>,
    engine: Engine,
    video: Option<display::DisplayPipe>,
) -> Result<()> {
    // Tune socket for low-latency inference: no Nagle, large buffers
    let _ = stream.set_nodelay(true);
    // Set large socket buffers via the underlying std socket
    #[cfg(unix)]
    {
        let fd = stream.as_raw_fd();
        let buf_size: libc::c_int = 256 * 1024;
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                &buf_size as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                &buf_size as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    // 1. Authenticate connection with handshake
    let _client_req = server_handshake(&mut stream, |req| {
        if !token.is_empty() && req.token == *token {
            (true, "Authentication successful".to_string())
        } else {
            (false, "Invalid authentication token".to_string())
        }
    })
    .await
    .context("Handshake failed")?;

    info!("Client handshake succeeded");

    // 2. Instantiate session state
    let mut session = SessionHandler::new(&engine);
    // Only the dedicated SSH session with its local decoder opts into this
    // framing. Direct ICD clients retain the normal lossless protocol.
    let display = std::env::var("V100_WIFI_DISPLAY").ok()
        .and_then(|v| v.parse::<u8>().ok()).filter(|q| (1..=100).contains(q));
    let fence_report = video.is_some() && std::env::var("V100_WIFI_FENCES").as_deref() == Ok("1");
    let mut exchanges = confirmed::Exchanges::new(video.is_some(), fence_report);
    if let (Some(_), SessionHandler::Vulkan(s)) = (&video, &mut session) {
        s.oa_msaa = std::env::var("V100_OA_MSAA").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        s.oa_bgra8 = std::env::var("V100_OA_BGRA8").as_deref() == Ok("1");
    }

    // 3. Process requests
    let mut perf = ServerPerf::new();
    // Strictly connection-scoped, after authentication. A control replay
    // uses this same binary and the original stateless reader.
    let mut history = if video.is_some()
        && exchanges.is_some()
    {
        use vkremote_wire::history::CommandHistory;
        match std::env::var("V100_OA_CACHE").as_deref() {
            Ok("1") => Some(CommandHistory::new()?),
            Ok("driver") => Some(CommandHistory::from_driver()?),
            _ => None,
        }
    } else {
        None
    };
    let log_cache = history.is_some() && std::env::var("V100_WIFI_TIMING").as_deref() == Ok("1");
    #[cfg(feature = "buffer-study")]
    let mut study = log_cache.then(buffer_study::Study::default);
    loop {
        let next = if let Some(cache) = &mut history {
            cache.read(&mut stream).await
        } else {
            read_msg(&mut stream, DEFAULT_MAX_FRAME_SIZE).await.map(|req| (req, None))
        };
        let req: Request = match next {
            Ok((msg, counters)) => {
                #[cfg(feature = "buffer-study")]
                if let Some(s) = &mut study {
                    s.observe(&msg, counters.as_ref().map_or(0, |c| c.raw));
                }
                if let (true, Some(c)) = (log_cache, counters) {
                    if let Some(pack_us) = c.driver_pack_us {
                        eprintln!("V100_DRIVER {} {} {} {} {}", c.id, pack_us, c.raw, c.wire, c.restore_us);
                    } else {
                        eprintln!("V100_CACHE {} {} {} {} {}", c.id, c.original, c.raw, c.wire, c.restore_us);
                    }
                }
                msg
            }
            Err(vkremote_wire::ProtocolError::Io(ref e))
                if e.kind() == std::io::ErrorKind::UnexpectedEof
                    || e.kind() == std::io::ErrorKind::ConnectionReset =>
            {
                break;
            }
            Err(e) => {
                return Err(e.into());
            }
        };

        let started = exchanges.as_mut().map(|stats| {
            stats.incoming(&req);
            std::time::Instant::now()
        });
        if let Some(pipe) = &video {
            pipe.flush_if_needed(&req)?;
        }

        let profile = vkremote_wire::perf::enabled().then(|| {
            let kind = std::mem::discriminant(&req);
            let name = perf.names.entry(kind).or_insert_with(|| vkremote_wire::perf::variant_name(&req)).clone();
            (name, std::time::Instant::now())
        });
        let mut resp: Response = session.handle_request(req);
        if let Some(pipe) = &video {
            pipe.dispatch(&mut resp)?;
        }
        if fence_report { session.report_completed_fences(&mut resp); }
        let packet = match (&mut exchanges, started) {
            (Some(stats), Some(start)) => stats.reply(&session, &resp, start)?,
            _ => None,
        };
        let profile = profile.map(|(name, start)| (name, start.elapsed().as_micros() as u64, std::time::Instant::now()));
        if let Some(bytes) = packet {
            stream.write_all(&bytes).await?;
        } else {
            write_response(&mut stream, &resp, display).await?;
        }
        if let Some((name, handle_us, start)) = profile {
            perf.record(name, handle_us, start.elapsed().as_micros() as u64);
        }
    }

    Ok(())
}

async fn write_response(stream: &mut TcpStream, response: &Response, quality: Option<u8>) -> Result<()> {
    if let Some(packet) = quality.and_then(|q| vkremote_wire::game_frame::display_packet(response, q)) {
        stream.write_all(&packet).await?;
    } else {
        write_msg(stream, response).await?;
    }
    Ok(())
}
