//! Stdin input reading for the thin client.
//!
//! On Unix, reads stdin bytes and forwards framed input to the main event loop.
//! The server handles semantic parsing. On Windows, crossterm may surface
//! terminal control strings as character key events, so the reader re-frames
//! those control bytes before forwarding semantic client input events.
//!
//! This is simpler and more reliable because:
//! - The server has the same input parsing code
//! - We avoid duplicating parsing logic in the client
//! - Host terminal control replies can be buffered or discarded before they leak

use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[cfg(unix)]
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::AsRawFd;
#[cfg(windows)]
use std::time::Duration;

use crate::client::events::ClientLoopEvent;

#[cfg(any(windows, test))]
#[path = "windows/mod.rs"]
mod windows_vti;

// ---------------------------------------------------------------------------
// Stdin reader thread
// ---------------------------------------------------------------------------

/// Reads raw bytes from stdin and sends them to the main event loop.
///
/// This runs on a dedicated thread because stdin reading is blocking.
/// The main loop receives the raw bytes and forwards them as
/// `ClientMessage::Input` to the server.
pub fn stdin_reader_loop(
    event_tx: crate::utils::perf::queue::Sender<ClientLoopEvent>,
    should_quit: &Arc<AtomicBool>,
    host_color_query_sent: bool,
    host_cell_size_query_sent: bool,
    host_palette_query_pending: Arc<AtomicBool>,
    host_palette_query_progress: Arc<AtomicU16>,
    host_mouse_capture_active: Arc<AtomicBool>,
    host_sgr_pixels_active: Arc<AtomicBool>,
) {
    #[cfg(windows)]
    {
        let _ = (
            host_color_query_sent,
            host_cell_size_query_sent,
            host_palette_query_pending,
            host_palette_query_progress,
            host_mouse_capture_active,
            host_sgr_pixels_active,
        );
        windows_stdin_reader_loop(event_tx, should_quit);
    }

    #[cfg(unix)]
    unix_stdin_reader_loop(
        event_tx,
        should_quit,
        host_color_query_sent,
        host_cell_size_query_sent,
        host_palette_query_pending,
        host_palette_query_progress,
        host_mouse_capture_active,
        host_sgr_pixels_active,
    );
}

#[cfg(unix)]
fn unix_stdin_reader_loop(
    event_tx: crate::utils::perf::queue::Sender<ClientLoopEvent>,
    should_quit: &Arc<AtomicBool>,
    host_color_query_sent: bool,
    host_cell_size_query_sent: bool,
    host_palette_query_pending: Arc<AtomicBool>,
    host_palette_query_progress: Arc<AtomicU16>,
    host_mouse_capture_active: Arc<AtomicBool>,
    host_sgr_pixels_active: Arc<AtomicBool>,
) {
    let stdin = io::stdin();
    let mut reader = stdin.lock();
    let mut scratch = [0u8; 4096];
    let mut framer = crate::protocol::keys::host::RawInputByteFramer::for_host_input();
    if host_color_query_sent {
        framer.host_color_query_sent();
        framer.enable_host_color_scheme_change_tracking();
        framer.enable_host_appearance_query_on_focus();
    }
    if host_cell_size_query_sent {
        framer.host_cell_size_query_sent();
    }
    let mut pending_palette = Vec::new();
    let mut pending_mode = None;
    let mut last_geometry = None;

    while !should_quit.load(Ordering::Acquire) {
        // Poll so a quit flag is noticed without consuming the next key, and
        // so a closed tty is not a read that blocks until SIGKILL.
        match stdin_read_ready(&reader, 100) {
            Some(StdinReady::Data) => {}
            Some(StdinReady::Closed) => {
                report_terminal_unavailable(&event_tx);
                return;
            }
            Some(StdinReady::Timeout) | None => continue,
        }
        if should_quit.load(Ordering::Acquire) {
            break;
        }
        match reader.read(&mut scratch) {
            Ok(0) => {
                report_terminal_unavailable(&event_tx);
                return;
            }
            Ok(n) => {
                let read_at = Instant::now();
                let sgr_pixels = *pending_mode
                    .get_or_insert_with(|| host_sgr_pixels_active.load(Ordering::Acquire));
                if sgr_pixels {
                    last_geometry = retain_geometry(
                        last_geometry,
                        crate::protocol::keys::mouse::HostGeometry::current(),
                    );
                }
                let chunks = framer.push(&scratch[..n]);
                if !framer.has_pending_input() {
                    pending_mode = None;
                }
                if !send_unix_input_chunks(
                    chunks,
                    read_at,
                    &event_tx,
                    &mut pending_palette,
                    &host_palette_query_pending,
                    &host_palette_query_progress,
                    sgr_pixels,
                    last_geometry,
                ) {
                    return;
                }

                if !flush_unix_idle_input(
                    &mut framer,
                    &reader,
                    read_at,
                    &event_tx,
                    &mut pending_palette,
                    &host_palette_query_pending,
                    &host_palette_query_progress,
                    &host_mouse_capture_active,
                    &host_sgr_pixels_active,
                    &mut pending_mode,
                    last_geometry,
                ) {
                    return;
                }
            }
            Err(err) => {
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                report_terminal_unavailable(&event_tx);
                return;
            }
        }
    }
}

#[cfg(unix)]
fn report_terminal_unavailable(event_tx: &crate::utils::perf::queue::Sender<ClientLoopEvent>) {
    let _ = event_tx.blocking_send(ClientLoopEvent::TerminalUnavailable(io::Error::new(
        io::ErrorKind::UnexpectedEof,
        "terminal closed",
    )));
}

#[cfg(unix)]
fn flush_unix_idle_input(
    framer: &mut crate::protocol::keys::host::RawInputByteFramer,
    reader: &impl AsRawFd,
    read_at: Instant,
    event_tx: &crate::utils::perf::queue::Sender<ClientLoopEvent>,
    pending_palette: &mut Vec<Vec<u8>>,
    host_palette_query_pending: &AtomicBool,
    host_palette_query_progress: &AtomicU16,
    host_mouse_capture_active: &AtomicBool,
    host_sgr_pixels_active: &AtomicBool,
    pending_mode: &mut Option<bool>,
    last_geometry: Option<crate::protocol::keys::mouse::HostGeometry>,
) -> bool {
    let timeout_ms =
        idle_flush_timeout_ms(framer, host_mouse_capture_active.load(Ordering::Acquire));
    if stdin_read_ready(reader, timeout_ms) == Some(StdinReady::Timeout) {
        let had_pending = framer.has_pending_input();
        let chunks = framer.flush_timeout();
        let held_escape = had_pending && chunks.is_empty();
        let sgr_pixels =
            pending_mode.unwrap_or_else(|| host_sgr_pixels_active.load(Ordering::Acquire));
        if !framer.has_pending_input() {
            *pending_mode = None;
        }
        let chunks_sent = send_unix_input_chunks(
            chunks,
            read_at,
            event_tx,
            pending_palette,
            host_palette_query_pending,
            host_palette_query_progress,
            sgr_pixels,
            last_geometry,
        );
        let palette_sent =
            flush_unix_palette_input(event_tx, pending_palette, host_palette_query_pending);
        if !chunks_sent || !palette_sent {
            return false;
        }
        if held_escape
            && stdin_read_ready(
                reader,
                crate::protocol::keys::host::RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS,
            ) == Some(StdinReady::Timeout)
        {
            let chunks = framer.flush_timeout();
            if !framer.has_pending_input() {
                *pending_mode = None;
            }
            if !send_unix_input_chunks(
                chunks,
                read_at,
                event_tx,
                pending_palette,
                host_palette_query_pending,
                host_palette_query_progress,
                sgr_pixels,
                last_geometry,
            ) {
                return false;
            }
        }
    }
    true
}

#[cfg(unix)]
fn send_unix_input_chunks(
    chunks: Vec<Vec<u8>>,
    read_at: Instant,
    event_tx: &crate::utils::perf::queue::Sender<ClientLoopEvent>,
    pending_palette: &mut Vec<Vec<u8>>,
    host_palette_query_pending: &AtomicBool,
    host_palette_query_progress: &AtomicU16,
    sgr_pixels: bool,
    geometry: Option<crate::protocol::keys::mouse::HostGeometry>,
) -> bool {
    for data in chunks {
        let palette_response = std::str::from_utf8(&data)
            .ok()
            .and_then(crate::utils::theme::color::parse_palette_color_response);
        if let Some((index, _color)) = palette_response {
            host_palette_query_progress.store(u16::from(index) + 1, Ordering::Release);
            if index == u8::MAX {
                host_palette_query_pending.store(false, Ordering::Release);
            }
            pending_palette.push(data);
            if pending_palette.len() == 256
                && !flush_unix_palette_input(event_tx, pending_palette, host_palette_query_pending)
            {
                return false;
            }
            continue;
        }
        let default_color_response = std::str::from_utf8(&data)
            .ok()
            .and_then(crate::utils::theme::color::parse_default_color_response)
            .is_some();
        if !default_color_response
            && !flush_unix_palette_input(event_tx, pending_palette, host_palette_query_pending)
        {
            return false;
        }
        let Some(event) = classify_unix_input(data, read_at, sgr_pixels, geometry) else {
            continue;
        };
        if event_tx.blocking_send(event).is_err() {
            if host_palette_query_pending.load(Ordering::Acquire) {
                continue;
            }
            return false;
        }
    }
    true
}

#[cfg(unix)]
fn retain_geometry(
    last: Option<crate::protocol::keys::mouse::HostGeometry>,
    observed: Option<crate::protocol::keys::mouse::HostGeometry>,
) -> Option<crate::protocol::keys::mouse::HostGeometry> {
    observed.or(last)
}

#[cfg(unix)]
fn classify_unix_input(
    data: Vec<u8>,
    read_at: Instant,
    sgr_pixels: bool,
    geometry: Option<crate::protocol::keys::mouse::HostGeometry>,
) -> Option<ClientLoopEvent> {
    if sgr_pixels && crate::protocol::keys::mouse::parse_report(&data).is_some() {
        return geometry.map(|geometry| ClientLoopEvent::PixelMouse(data, geometry));
    }
    Some(ClientLoopEvent::StdinInput { data, read_at })
}

#[cfg(unix)]
fn flush_unix_palette_input(
    event_tx: &crate::utils::perf::queue::Sender<ClientLoopEvent>,
    pending_palette: &mut Vec<Vec<u8>>,
    host_palette_query_pending: &AtomicBool,
) -> bool {
    if pending_palette.is_empty() {
        return true;
    }
    let data = std::mem::take(pending_palette).concat();
    let delivered = event_tx
        .blocking_send(ClientLoopEvent::StdinInput {
            data,
            read_at: Instant::now(),
        })
        .is_ok();
    delivered || host_palette_query_pending.load(Ordering::Acquire)
}

#[cfg(unix)]
fn idle_flush_timeout_ms(
    framer: &crate::protocol::keys::host::RawInputByteFramer,
    host_mouse_capture_active: bool,
) -> i32 {
    if host_mouse_capture_active
        && (framer.has_pending_lone_escape() || framer.has_pending_incomplete_mouse_sequence())
    {
        crate::protocol::keys::host::MOUSE_ACTIVE_ESCAPE_SEQUENCE_FLUSH_TIMEOUT_MS
    } else {
        crate::protocol::keys::host::RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS
    }
}

#[cfg(windows)]
fn windows_stdin_reader_loop(
    event_tx: crate::utils::perf::queue::Sender<ClientLoopEvent>,
    should_quit: &Arc<AtomicBool>,
) {
    if !super::setup::windows_vti_input_backend_enabled() {
        windows_crossterm_reader_loop(event_tx, should_quit);
    } else {
        match windows_vti::console_input_handle() {
            Ok(handle) if windows_vti::virtual_terminal_input_enabled(handle) => {
                windows_vti::raw_console_reader_loop(handle, event_tx, should_quit);
            }
            _ => windows_crossterm_reader_loop(event_tx, should_quit),
        }
    }
}

#[cfg(windows)]
fn windows_crossterm_reader_loop(
    event_tx: crate::utils::perf::queue::Sender<ClientLoopEvent>,
    should_quit: &Arc<AtomicBool>,
) {
    let mut framer = crate::protocol::keys::host::RawInputFramer::for_host_input();

    while !should_quit.load(Ordering::Acquire) {
        match crossterm::event::poll(Duration::from_millis(10)) {
            Ok(true) => {}
            Ok(false) => {
                if framer.has_pending_input() {
                    tracing::debug!("windows input raw sequence timed out; flushing");
                    if !send_windows_raw_events(framer.flush_timeout(), Instant::now(), &event_tx) {
                        return;
                    }
                }
                continue;
            }
            Err(_) => break,
        }

        let event = match crossterm::event::read() {
            Ok(event) => event,
            Err(_) => break,
        };
        let read_at = Instant::now();

        let raw_sequence_pending = framer.has_pending_input();
        if let Some(bytes) = windows_key_raw_bytes(&event, raw_sequence_pending) {
            tracing::debug!(
                bytes = ?bytes,
                pending_before = raw_sequence_pending,
                "windows input routed through raw framer"
            );
            if !send_windows_raw_events(framer.push(&bytes), read_at, &event_tx) {
                return;
            }
            continue;
        }

        if raw_sequence_pending {
            tracing::debug!("windows input raw sequence interrupted by semantic event; flushing");
            if !send_windows_raw_events(framer.flush_timeout(), read_at, &event_tx) {
                return;
            }
        }

        if windows_event_is_control_key(&event) {
            tracing::debug!(event = ?event, "windows control key forwarded as semantic input");
        }

        let Some(event) = windows_crossterm_input_event(event) else {
            continue;
        };
        if event_tx
            .blocking_send(ClientLoopEvent::StdinEvents {
                events: vec![event],
                read_at,
            })
            .is_err()
        {
            return;
        }
    }

    if framer.has_pending_input() {
        let _ = send_windows_raw_events(framer.flush_timeout(), Instant::now(), &event_tx);
    }
}

#[cfg(any(windows, test))]
fn windows_crossterm_input_event(
    event: crossterm::event::Event,
) -> Option<crate::protocol::wire::ClientInputEvent> {
    let event = crate::protocol::wire::ClientInputEvent::from_crossterm(event)?;
    match event {
        crate::protocol::wire::ClientInputEvent::Key {
            code: crate::protocol::wire::ClientKeyCode::Char(codepoint),
            modifiers: 0,
            kind: crate::protocol::wire::ClientKeyKind::Press,
            source,
            ..
        } => Some(crate::protocol::wire::ClientInputEvent::Key {
            code: crate::protocol::wire::ClientKeyCode::Char(codepoint),
            modifiers: 0,
            kind: crate::protocol::wire::ClientKeyKind::Press,
            repeat_count: 1,
            generated_text: Some(codepoint.to_string()),
            source,
        }),
        event => Some(event),
    }
}

#[cfg(windows)]
fn windows_event_is_control_key(event: &crossterm::event::Event) -> bool {
    use crossterm::event::{Event, KeyModifiers};

    matches!(
        event,
        Event::Key(key)
            if key.modifiers.contains(KeyModifiers::CONTROL)
                || matches!(key.code, crossterm::event::KeyCode::Char(ch) if ch.is_control())
    )
}

#[cfg(any(windows, test))]
fn windows_key_raw_bytes(
    event: &crossterm::event::Event,
    raw_sequence_pending: bool,
) -> Option<Vec<u8>> {
    use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};

    let Event::Key(key) = event else {
        return None;
    };
    if key.kind == KeyEventKind::Release {
        return None;
    }

    match key.code {
        KeyCode::Esc if key.modifiers.is_empty() => Some(vec![0x1b]),
        KeyCode::Char('[') if !raw_sequence_pending && key.modifiers == KeyModifiers::CONTROL => {
            Some(vec![0x1b])
        }
        KeyCode::Char(ch)
            if !raw_sequence_pending
                && matches!(ch, 'i' | 'I')
                && key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            let mut buf = [0; 4];
            Some(ch.encode_utf8(&mut buf).as_bytes().to_vec())
        }
        KeyCode::Char(ch) if raw_sequence_pending || ch.is_control() => {
            let mut bytes = Vec::new();
            if key.modifiers.contains(KeyModifiers::ALT) {
                bytes.push(0x1b);
            }
            let mut buf = [0; 4];
            bytes.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            Some(bytes)
        }
        _ => None,
    }
}

#[cfg(windows)]
fn send_windows_raw_events(
    events: Vec<crate::protocol::keys::host::RawInputEvent>,
    read_at: Instant,
    event_tx: &crate::utils::perf::queue::Sender<ClientLoopEvent>,
) -> bool {
    let raw_event_count = events.len();
    let events = events
        .into_iter()
        .filter_map(windows_client_input_event_from_raw)
        .collect::<Vec<_>>();
    if events.is_empty() {
        return true;
    }

    tracing::debug!(
        raw_event_count,
        forwarded_event_count = events.len(),
        "windows raw-framed input events forwarded"
    );
    event_tx
        .blocking_send(ClientLoopEvent::StdinEvents { events, read_at })
        .is_ok()
}

#[cfg(any(windows, test))]
fn windows_client_input_event_from_raw(
    event: crate::protocol::keys::host::RawInputEvent,
) -> Option<crate::protocol::wire::ClientInputEvent> {
    match event {
        crate::protocol::keys::host::RawInputEvent::Text(text) => Some(
            crate::protocol::wire::ClientInputEvent::TextCommit(text.into_string()),
        ),
        crate::protocol::keys::host::RawInputEvent::Key(key) => {
            let code = crate::protocol::wire::ClientKeyCode::from_crossterm(key.code)?;
            let modifiers = key.modifiers.bits();
            let kind = crate::protocol::wire::ClientKeyKind::from_crossterm(key.kind);
            let source = if let Some(bytes) = key.vt_bytes() {
                crate::protocol::wire::ClientKeySource::Vt {
                    bytes: bytes.to_vec(),
                }
            } else if let Some(record) = key.windows_record() {
                crate::protocol::wire::ClientKeySource::WindowsConsole { record }
            } else {
                crate::protocol::wire::ClientKeySource::Synthesized
            };
            Some(crate::protocol::wire::ClientInputEvent::Key {
                code,
                modifiers,
                kind,
                repeat_count: key.repeat_count,
                generated_text: key.generated_text.clone(),
                source,
            })
        }
        crate::protocol::keys::host::RawInputEvent::Mouse(mouse) => {
            Some(crate::protocol::wire::ClientInputEvent::Mouse {
                kind: crate::protocol::wire::ClientMouseKind::from_crossterm(mouse.kind),
                column: mouse.column,
                row: mouse.row,
                modifiers: mouse.modifiers.bits(),
            })
        }
        crate::protocol::keys::host::RawInputEvent::Paste(text) => {
            Some(crate::protocol::wire::ClientInputEvent::Paste { text })
        }
        crate::protocol::keys::host::RawInputEvent::OuterFocusGained => {
            Some(crate::protocol::wire::ClientInputEvent::FocusGained)
        }
        crate::protocol::keys::host::RawInputEvent::OuterFocusLost => {
            Some(crate::protocol::wire::ClientInputEvent::FocusLost)
        }
        crate::protocol::keys::host::RawInputEvent::HostDefaultColor { .. }
        | crate::protocol::keys::host::RawInputEvent::HostPaletteColors { .. }
        | crate::protocol::keys::host::RawInputEvent::HostColorSchemeChanged(_)
        | crate::protocol::keys::host::RawInputEvent::HostCellSizeReport { .. }
        | crate::protocol::keys::host::RawInputEvent::Unsupported => None,
    }
}

#[cfg(unix)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum StdinReady {
    Data,
    Closed,
    Timeout,
}

#[cfg(unix)]
fn stdin_read_ready<R: AsRawFd>(reader: &R, timeout_ms: i32) -> Option<StdinReady> {
    poll_read_ready(reader.as_raw_fd(), timeout_ms)
}

#[cfg(unix)]
fn poll_read_ready(fd: i32, timeout_ms: i32) -> Option<StdinReady> {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    unsafe extern "C" {
        fn poll(fds: *mut PollFd, nfds: usize, timeout: i32) -> i32;
    }

    const POLLIN: i16 = 0x0001;
    const POLLERR: i16 = 0x0008;
    // POLLHUP is 0x10 on macOS and Linux. A closed master must wake the reader
    // even when no bytes are queued. Do not treat POLLHUP as EOF by itself:
    // some ptys report it while the master is still open.
    const POLLHUP: i16 = 0x0010;
    const POLLNVAL: i16 = 0x0020;

    let mut pfd = PollFd {
        fd,
        events: POLLIN,
        revents: 0,
    };

    let result = unsafe { poll(&mut pfd as *mut PollFd, 1, timeout_ms) };
    if result < 0 {
        return None;
    }
    if result == 0 {
        return Some(StdinReady::Timeout);
    }
    if pfd.revents & (POLLERR | POLLNVAL) != 0 {
        return Some(StdinReady::Closed);
    }
    if pfd.revents & POLLIN != 0 {
        return Some(StdinReady::Data);
    }
    if pfd.revents & POLLHUP != 0 {
        return Some(StdinReady::Closed);
    }
    Some(StdinReady::Timeout)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(all(test, unix))]
mod tests {
    // The stdin reader thread is hard to unit test since it reads from actual stdin.
    // Integration tests will verify the full client→server input flow.
    // Here we test the event type construction.

    use super::*;

    #[cfg(unix)]
    #[test]
    fn stdin_input_event_carries_raw_bytes() {
        let data = vec![0x1b, b'[', b'A']; // Up arrow escape sequence
        let now = Instant::now();
        let event = ClientLoopEvent::StdinInput {
            data: data.clone(),
            read_at: now,
        };
        match event {
            ClientLoopEvent::StdinInput { data: d, read_at } => {
                assert_eq!(d, data);
                assert_eq!(read_at, now);
            }
            _ => panic!("expected StdinInput event"),
        }
    }

    #[test]
    fn pixel_mouse_classification_is_narrow_and_uses_read_geometry() {
        let geometry = crate::protocol::keys::mouse::HostGeometry::new(80, 24, 800, 480).unwrap();
        let report = b"\x1b[<35;321;241M".to_vec();
        let now = Instant::now();
        let Some(ClientLoopEvent::PixelMouse(data, captured)) =
            classify_unix_input(report.clone(), now, true, Some(geometry))
        else {
            panic!("expected dedicated pixel mouse event");
        };
        assert_eq!(data, report);
        assert_eq!(captured, geometry);
        assert!(classify_unix_input(report, now, true, None).is_none());

        for raw in [
            b"key".as_slice(),
            b"\x1b[200~paste\x1b[201~".as_slice(),
            b"\x1b_Gi=7;unrelated\x1b\\".as_slice(),
            b"\x1b[<35;2;3Mtail".as_slice(),
        ] {
            let Some(ClientLoopEvent::StdinInput { data, read_at }) =
                classify_unix_input(raw.to_vec(), now, true, Some(geometry))
            else {
                panic!("unrelated input must remain raw");
            };
            assert_eq!(data, raw);
            assert_eq!(read_at, now);
        }
    }

    #[test]
    fn transient_geometry_failure_keeps_last_real_value() {
        let geometry = crate::protocol::keys::mouse::HostGeometry::new(80, 24, 800, 480).unwrap();
        assert_eq!(retain_geometry(Some(geometry), None), Some(geometry));
    }

    #[test]
    fn palette_replies_are_forwarded_as_one_input_batch() {
        let (tx, mut rx) = crate::utils::perf::queue::channel(4);
        let mut pending = Vec::new();
        let palette_query_pending = AtomicBool::new(true);
        let palette_query_progress = AtomicU16::new(0);
        assert!(send_unix_input_chunks(
            vec![
                b"\x1b]4;0;rgb:1111/2222/3333\x1b\\".to_vec(),
                b"\x1b]4;1;rgb:4444/5555/6666\x1b\\".to_vec(),
            ],
            Instant::now(),
            &tx,
            &mut pending,
            &palette_query_pending,
            &palette_query_progress,
            false,
            None,
        ));
        assert!(rx.try_recv().is_err());
        assert!(palette_query_pending.load(Ordering::Acquire));
        assert_eq!(palette_query_progress.load(Ordering::Acquire), 2);

        assert!(flush_unix_palette_input(
            &tx,
            &mut pending,
            &palette_query_pending,
        ));
        let ClientLoopEvent::StdinInput { data, .. } = rx.try_recv().unwrap() else {
            panic!("expected palette input batch");
        };
        assert_eq!(
            data.windows(4)
                .filter(|window| *window == b"\x1b]4;")
                .count(),
            2
        );
        assert!(pending.is_empty());
    }

    #[test]
    fn final_palette_reply_releases_shutdown_drain() {
        let (tx, _rx) = crate::utils::perf::queue::channel(4);
        let mut pending = Vec::new();
        let palette_query_pending = AtomicBool::new(true);
        let palette_query_progress = AtomicU16::new(0);

        assert!(send_unix_input_chunks(
            vec![b"\x1b]4;255;rgb:eeee/eeee/eeee\x1b\\".to_vec()],
            Instant::now(),
            &tx,
            &mut pending,
            &palette_query_pending,
            &palette_query_progress,
            false,
            None,
        ));

        assert!(!palette_query_pending.load(Ordering::Acquire));
        assert_eq!(palette_query_progress.load(Ordering::Acquire), 256);
    }

    #[test]
    fn shutdown_palette_drain_survives_a_closed_event_receiver_until_final_reply() {
        let (tx, rx) = crate::utils::perf::queue::channel(4);
        drop(rx);
        let mut pending = Vec::new();
        let palette_query_pending = AtomicBool::new(true);
        let palette_query_progress = AtomicU16::new(0);

        assert!(send_unix_input_chunks(
            vec![
                b"\x1b]4;0;rgb:1111/2222/3333\x1b\\".to_vec(),
                b"interleaved input".to_vec(),
            ],
            Instant::now(),
            &tx,
            &mut pending,
            &palette_query_pending,
            &palette_query_progress,
            false,
            None,
        ));
        assert!(palette_query_pending.load(Ordering::Acquire));
        assert_eq!(palette_query_progress.load(Ordering::Acquire), 1);

        assert!(!send_unix_input_chunks(
            vec![
                b"\x1b]4;255;rgb:eeee/eeee/eeee\x1b\\".to_vec(),
                b"interleaved input".to_vec(),
            ],
            Instant::now(),
            &tx,
            &mut pending,
            &palette_query_pending,
            &palette_query_progress,
            false,
            None,
        ));
        assert!(!palette_query_pending.load(Ordering::Acquire));
        assert_eq!(palette_query_progress.load(Ordering::Acquire), 256);
    }

    #[test]
    fn raw_input_idle_flush_timeout_keeps_escape_responsive() {
        let timeout_ms =
            std::hint::black_box(crate::protocol::keys::host::RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS);
        assert!(timeout_ms <= 20);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn windows_repeated_escape_keeps_second_escape_pending() {
        let mut framer = crate::protocol::keys::host::RawInputFramer::for_host_input();

        let events = framer.push(b"\x1b\x1b");

        assert_eq!(events.len(), 1);
        assert!(framer.has_pending_input());
        assert_eq!(framer.flush_timeout().len(), 1);
    }

    #[test]
    fn mouse_active_escape_sequences_get_longer_reassembly_window() {
        let mut escape = crate::protocol::keys::host::RawInputByteFramer::default();
        assert!(escape.push(b"\x1b").is_empty());
        let mut sgr_mouse = crate::protocol::keys::host::RawInputByteFramer::default();
        assert!(sgr_mouse.push(b"\x1b[<3").is_empty());
        let mut default_mouse = crate::protocol::keys::host::RawInputByteFramer::default();
        assert!(default_mouse.push(b"\x1b[MC").is_empty());
        let mut unrelated = crate::protocol::keys::host::RawInputByteFramer::default();
        assert!(unrelated.push(b"\x1b[49:33;2:").is_empty());

        for framer in [&escape, &sgr_mouse, &default_mouse, &unrelated] {
            assert_eq!(
                idle_flush_timeout_ms(framer, false),
                crate::protocol::keys::host::RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS
            );
        }
        for framer in [&escape, &sgr_mouse, &default_mouse] {
            assert_eq!(
                idle_flush_timeout_ms(framer, true),
                crate::protocol::keys::host::MOUSE_ACTIVE_ESCAPE_SEQUENCE_FLUSH_TIMEOUT_MS
            );
        }
        assert_eq!(
            idle_flush_timeout_ms(&unrelated, true),
            crate::protocol::keys::host::RAW_INPUT_IDLE_FLUSH_TIMEOUT_MS
        );

        let mouse_timeout_ms = std::hint::black_box(
            crate::protocol::keys::host::MOUSE_ACTIVE_ESCAPE_SEQUENCE_FLUSH_TIMEOUT_MS,
        );
        assert!(mouse_timeout_ms > 100);
    }
}

#[cfg(test)]
mod windows_tests {
    use super::*;
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn windows_control_chars_are_reframed_as_raw_bytes() {
        let escape = Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::empty()));
        assert_eq!(
            windows_key_raw_bytes(&escape, false).as_deref(),
            Some(b"\x1b".as_slice())
        );

        let enter = Event::Key(KeyEvent::new(KeyCode::Char('\r'), KeyModifiers::empty()));
        assert_eq!(
            windows_key_raw_bytes(&enter, false).as_deref(),
            Some(b"\r".as_slice())
        );

        let printable = Event::Key(KeyEvent::new(KeyCode::Char('n'), KeyModifiers::empty()));
        assert_eq!(windows_key_raw_bytes(&printable, false), None);

        let pending_arrow_tail =
            Event::Key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::empty()));
        assert_eq!(
            windows_key_raw_bytes(&pending_arrow_tail, true).as_deref(),
            Some(b"[".as_slice())
        );
    }

    #[test]
    fn windows_crossterm_printable_press_keeps_key_semantics_and_text() {
        let event = Event::Key(KeyEvent::new(KeyCode::Char('你'), KeyModifiers::empty()));

        assert_eq!(
            windows_crossterm_input_event(event),
            Some(crate::protocol::wire::ClientInputEvent::Key {
                code: crate::protocol::wire::ClientKeyCode::Char('你'),
                modifiers: 0,
                kind: crate::protocol::wire::ClientKeyKind::Press,
                repeat_count: 1,
                generated_text: Some("你".to_string()),
                source: crate::protocol::wire::ClientKeySource::Synthesized,
            })
        );
    }

    #[test]
    fn windows_ctrl_bracket_starts_raw_escape_sequence() {
        let ctrl_bracket = Event::Key(KeyEvent::new(KeyCode::Char('['), KeyModifiers::CONTROL));
        assert_eq!(
            windows_key_raw_bytes(&ctrl_bracket, false).as_deref(),
            Some(b"\x1b".as_slice())
        );

        let mut framer = crate::protocol::keys::host::RawInputFramer::default();
        assert!(framer.push(b"\x1b").is_empty());
        let events = framer.push(b"[<35;48;26M");
        assert_eq!(events.len(), 1);

        let event = windows_client_input_event_from_raw(events.into_iter().next().unwrap())
            .expect("raw mouse converts");
        assert!(matches!(
            event,
            crate::protocol::wire::ClientInputEvent::Mouse {
                kind: crate::protocol::wire::ClientMouseKind::Moved,
                column: 47,
                row: 25,
                modifiers: _,
            }
        ));
    }

    #[test]
    fn windows_ctrl_shift_bracket_stays_semantic() {
        let ctrl_shift_bracket = Event::Key(KeyEvent::new(
            KeyCode::Char('['),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert_eq!(windows_key_raw_bytes(&ctrl_shift_bracket, false), None);
    }

    #[cfg(windows)]
    #[test]
    fn windows_ctrl_d_semantic_event_encodes_to_eot() {
        let event = Event::Key(KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL));
        assert_eq!(windows_key_raw_bytes(&event, false), None);

        let event = crate::protocol::wire::ClientInputEvent::from_crossterm(event)
            .expect("ctrl-d converts");
        let raw = event.to_raw_input_event();
        let crate::protocol::keys::host::RawInputEvent::Key(key) = raw else {
            panic!("expected key");
        };
        assert_eq!(key.code, KeyCode::Char('d'));
        assert_eq!(key.modifiers, KeyModifiers::CONTROL);
        assert_eq!(
            crate::protocol::keys::encode_terminal_key(
                key,
                crate::protocol::keys::KeyboardProtocol::Legacy
            ),
            b"\x04"
        );
    }

    #[test]
    fn windows_pasted_printable_ctrl_i_routes_as_literal_i() {
        let event = Event::Key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::CONTROL));
        assert_eq!(
            windows_key_raw_bytes(&event, false).as_deref(),
            Some(b"i".as_slice())
        );

        let event = Event::Key(KeyEvent::new(
            KeyCode::Char('I'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        ));
        assert_eq!(
            windows_key_raw_bytes(&event, false).as_deref(),
            Some(b"I".as_slice())
        );
    }

    #[test]
    fn windows_eot_control_char_normalizes_to_ctrl_d() {
        let event = Event::Key(KeyEvent::new(KeyCode::Char('\u{4}'), KeyModifiers::empty()));
        let bytes = windows_key_raw_bytes(&event, false).expect("eot routes through raw framer");
        assert_eq!(bytes, b"\x04");

        let mut framer = crate::protocol::keys::host::RawInputFramer::default();
        let events = framer.push(&bytes);
        assert_eq!(events.len(), 1);

        let event = windows_client_input_event_from_raw(events.into_iter().next().unwrap())
            .expect("raw eot converts");
        assert_eq!(
            event,
            crate::protocol::wire::ClientInputEvent::Key {
                code: crate::protocol::wire::ClientKeyCode::Char('d'),
                modifiers: KeyModifiers::CONTROL.bits(),
                kind: crate::protocol::wire::ClientKeyKind::Press,
                repeat_count: 1,
                generated_text: None,
                source: crate::protocol::wire::ClientKeySource::Vt { bytes: vec![4] },
            }
        );
    }

    #[test]
    fn windows_pending_escape_sequence_converts_to_semantic_arrow() {
        let mut framer = crate::protocol::keys::host::RawInputFramer::default();
        assert!(framer.push(b"\x1b").is_empty());
        assert!(framer.push(b"[").is_empty());
        let events = framer.push(b"A");
        assert_eq!(events.len(), 1);

        let event = windows_client_input_event_from_raw(events.into_iter().next().unwrap())
            .expect("raw arrow converts");
        assert_eq!(
            event,
            crate::protocol::wire::ClientInputEvent::Key {
                code: crate::protocol::wire::ClientKeyCode::Up,
                modifiers: 0,
                kind: crate::protocol::wire::ClientKeyKind::Press,
                repeat_count: 1,
                generated_text: None,
                source: crate::protocol::wire::ClientKeySource::Vt {
                    bytes: b"\x1b[A".to_vec()
                },
            }
        );
    }

    #[test]
    fn windows_bare_escape_flushes_to_semantic_escape() {
        let mut framer = crate::protocol::keys::host::RawInputFramer::default();
        assert!(framer.push(b"\x1b").is_empty());
        let events = framer.flush_timeout();
        assert_eq!(events.len(), 1);

        let event = windows_client_input_event_from_raw(events.into_iter().next().unwrap())
            .expect("raw escape converts");
        assert_eq!(
            event,
            crate::protocol::wire::ClientInputEvent::Key {
                code: crate::protocol::wire::ClientKeyCode::Esc,
                modifiers: 0,
                kind: crate::protocol::wire::ClientKeyKind::Press,
                repeat_count: 1,
                generated_text: None,
                source: crate::protocol::wire::ClientKeySource::Vt { bytes: vec![0x1b] },
            }
        );
    }
}
