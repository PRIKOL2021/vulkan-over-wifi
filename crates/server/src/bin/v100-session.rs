//! One V100 session owned by an SSH channel. No public socket, config or daemon.
use anyhow::{ensure, Context, Result};
use std::io::{BufRead, Read, Write};
use tokio::net::TcpListener;
use vkremote_server::{display::DisplayPipe, serve_with_display, Engine};

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .with_env_filter("warn")
        .init();
    let port: u16 = std::env::args().nth(1).context("missing port")?.parse()?;
    let mut token = String::new();
    std::io::stdin().read_line(&mut token)?;
    let token = token.trim().to_owned();
    ensure!(token.len() == 64 && token.bytes().all(|b| b.is_ascii_hexdigit()), "invalid session");
    let (video, ack) = match std::env::var("V100_WIFI_PIPELINE") {
        Ok(value) => {
            let (pipe, done) = DisplayPipe::start(value.parse()?)?;
            (Some(pipe), Some(done))
        }
        Err(_) => (None, None),
    };
    // EOF on SSH stdin, including after a dropped connection, ends this process.
    // A client crash may leave an unfinished GPU submission on another thread.
    // This process owns a single disposable session. Avoid blocking on drivers'
    // atexit handlers during its final teardown.
    std::thread::spawn(move || {
        let mut input = std::io::stdin().lock();
        if let Some(done) = ack {
            let mut bytes = [0; 4];
            while input.read_exact(&mut bytes).is_ok() {
                let at = std::time::Instant::now();
                if done.try_send((u32::from_le_bytes(bytes), at)).is_err() { break; }
            }
        } else {
            let _ = input.fill_buf();
        }
        #[cfg(unix)]
        unsafe { libc::_exit(0) }
        #[cfg(not(unix))]
        std::process::exit(0);
    });
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let index = std::env::var("VULKAN_WIFI_INDEX")
        .map_or(Ok(0usize), |s| s.parse::<usize>())?;
    let engine = Engine::new(Some(index), false)?;
    let props = engine.snapshot().properties;
    ensure!(!props.device_name.is_empty(), "Missing Vulkan device name");
    println!("V100_READY {} {}", port, props.device_name);
    std::io::stdout().flush()?;
    serve_with_display(listener, token, engine, video).await
}
