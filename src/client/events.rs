use crate::protocol::wire::ServerMessage;
use std::io;

/// Internal events for the client event loop.
pub(super) enum ClientLoopEvent {
    #[cfg(unix)]
    StdinInput(Vec<u8>),
    /// Coalesced framed Unix stdin chunks, preserving frame boundaries so a
    /// timed-out Escape frame never merges with the next printable key.
    #[cfg(unix)]
    StdinInputFrames(Vec<Vec<u8>>),
    #[cfg(unix)]
    PixelMouse(Vec<u8>, crate::protocol::keys::mouse::HostGeometry),
    #[cfg(windows)]
    StdinEvents(Vec<crate::protocol::wire::ClientInputEvent>),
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
