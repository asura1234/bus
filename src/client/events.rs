use crate::protocol::wire::ServerMessage;
use std::io;
use std::time::Instant;

/// Internal events for the client event loop.
pub(super) enum ClientLoopEvent {
    #[cfg(unix)]
    StdinInput {
        data: Vec<u8>,
        read_at: Instant,
    },
    #[cfg(unix)]
    PixelMouse(Vec<u8>, crate::protocol::keys::mouse::HostGeometry),
    #[cfg(windows)]
    StdinEvents {
        events: Vec<crate::protocol::wire::ClientInputEvent>,
        read_at: Instant,
    },
    Resize(u16, u16, u32, u32, bool),
    TerminalUnavailable(io::Error),
    ServerMessage {
        connection_id: u64,
        message: Box<ServerMessage>,
        payload_bytes: u32,
    },
    ServerDisconnected {
        connection_id: u64,
    },
    Timer,
}
