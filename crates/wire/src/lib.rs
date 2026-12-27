pub mod compression;
pub mod framing;
pub mod history;
#[cfg(any(feature = "frame-encode", feature = "frame-decode"))]
pub mod game_frame;
pub mod perf;
pub mod sync;
pub mod types;

pub use compression::{compress, compress_with_level, decompress};
pub use framing::{
    client_handshake, read_msg, server_handshake, write_msg, ClientHandshake, ProtocolError,
    ServerHandshake, CURRENT_PROTOCOL_VERSION, DEFAULT_MAX_FRAME_SIZE, MAGIC,
};
pub use sync::{MemorySyncTracker, CHUNK_SIZE};
pub use types::*;
