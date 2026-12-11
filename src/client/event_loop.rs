//! Input, resize, timer, and connection event coordination.
#[cfg(test)]
#[path = "tests/event_loop_test.rs"]
mod tests;
#[cfg(not(windows))]
use crate::client::host_terminal::geometry::query_host_terminal_appearance;
#[cfg(unix)]
use crate::client::host_terminal::geometry::{
    reported_cell_size_from_events, store_reported_cell_size,
};
use crate::{
    platform::ipc::LocalStream,
    protocol::wire::{ClientMessage, MAX_GRAPHICS_FRAME_SIZE},
};
use std::{
    io::{self, Write as _},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tracing::{info, warn};
use {
    super::{perf, server_messages, timer},
    crate::client::{
        compositor as shell,
        connection::{
            bootstrap as endpoint, handshake, requests as endpoint_commands,
            start_endpoint_transport, write_to_server,
        },
        effects::{client_shell_resize_message, finish_client_shell_input},
        errors::ClientError,
        events::ClientLoopEvent,
        host_terminal::{
            geometry::{
                host_cell_size_query_required, query_host_cell_size, query_host_terminal_theme,
                resize_poll_loop, should_query_host_terminal_theme,
            },
            input,
            setup::{set_mouse_capture, should_draw_host_cursor},
        },
        run::{ClientInputLifecycle, ClientLoopConfig},
        state::ClientState,
    },
};

/// The main client event loop.
///
/// Uses a threaded architecture:
/// - stdin reader thread → sends raw input bytes to main loop
/// - resize poller thread → sends resize events to main loop
/// - server reader thread → reads ServerMessages and sends to main loop
/// - main loop: coordinates input, output, and server communication
pub(super) async fn run_client_loop(
    initial: Option<(LocalStream, handshake::HandshakeResult)>,
    cols: u16,
    rows: u16,
    initial_cell_width_px: u32,
    initial_cell_height_px: u32,
    initial_pixel_geometry_exact: bool,
    should_quit: Arc<AtomicBool>,
    input_lifecycle: ClientInputLifecycle,
    config: ClientLoopConfig,
) -> Result<(), ClientError> {
    let geometry = InitialClientGeometry {
        cols,
        rows,
        cell_width_px: initial_cell_width_px,
        cell_height_px: initial_cell_height_px,
        pixel_geometry_exact: initial_pixel_geometry_exact,
    };
    // Stdin stays on its own high-priority channel so keyboard input precedes
    // server frames and overdue timer ticks, with bounded fairness yields during
    // sustained typing so timers and server disconnects cannot starve.
    let (event_tx, mut event_rx) = crate::utils::perf::queue::channel::<ClientLoopEvent>(256);
    let (stdin_tx, mut stdin_rx) = crate::utils::perf::queue::channel::<ClientLoopEvent>(256);
    let mut driver = start_client_loop(
        initial,
        geometry,
        &should_quit,
        input_lifecycle,
        config,
        &event_tx,
        stdin_tx,
    )?;
    let _output_route = driver.state.output.route();
    let mut client_timer = timer::ClientLoopTimer::new();
    let mut stdin_open = true;
    let mut fairness = StdinFairness::default();
    let mut deferred_stdin: Option<ClientLoopEvent> = None;
    while !should_quit.load(Ordering::Acquire) {
        let timer_delay = driver
            .state
            .shell
            .as_ref()
            .map_or(Duration::from_millis(100), |shell| {
                shell.timer_delay(std::time::Instant::now())
            });
        let mut timer_deadline = client_timer.deadline(std::time::Instant::now(), timer_delay);
        if let Some(settle) = driver.resize_settle_deadline {
            timer_deadline = timer_deadline.min(settle);
        }
        let event = next_stdin_or_select(
            &mut deferred_stdin,
            &mut stdin_rx,
            &mut stdin_open,
            &mut event_rx,
            timer_deadline,
            &mut fairness,
        )
        .await;

        let now = std::time::Instant::now();
        if matches!(event, ClientLoopEvent::Timer) {
            perf::TIMER_LAG.record(now.saturating_duration_since(timer_deadline));
        }
        perf::EVENT_QUEUE.observe((event_rx.len() + stdin_rx.len()) as u64);
        let _busy = perf::UI_LOOP.enter(perf::event_stage(&event));
        match driver.handle_event(event, now, &mut client_timer) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => return Err(error),
        }
    }
    // Clean exit (Ctrl+Q). Send Detach before closing.
    let _ = write_to_server(&mut driver.write_stream, &ClientMessage::Detach);
    let _ = crate::client::host_terminal::output::stdout().flush();
    Ok(())
}

/// Tracks competing stdin turns independently for `event_rx` (server/control)
/// and the client timer so non-stdin traffic and idle typing pauses never delay
/// the first key of a burst, while sustained stdin cannot starve ready timers
/// or server events.
#[derive(Default)]
struct StdinFairness {
    stdin_turns_since_event: usize,
    stdin_turns_since_timer: usize,
}

impl StdinFairness {
    const MAX_STDIN_TURNS_WITHOUT_NON_STDIN: usize = 8;

    fn poll_due_non_stdin(
        &mut self,
        event_rx: &mut crate::utils::perf::queue::Receiver<ClientLoopEvent>,
        timer_deadline: std::time::Instant,
    ) -> Option<ClientLoopEvent> {
        let timer_due = self.stdin_turns_since_timer >= Self::MAX_STDIN_TURNS_WITHOUT_NON_STDIN
            && std::time::Instant::now() >= timer_deadline;
        let event_due = self.stdin_turns_since_event >= Self::MAX_STDIN_TURNS_WITHOUT_NON_STDIN;
        // Prefer whichever overdue non-stdin source has waited through more
        // competing stdin turns so both server events and overdue timers
        // progress with bounded cadence under sustained typing.
        if timer_due && (!event_due || self.stdin_turns_since_timer >= self.stdin_turns_since_event)
        {
            self.stdin_turns_since_timer = 0;
            return Some(ClientLoopEvent::Timer);
        }
        if event_due {
            if let Ok(non_stdin) = event_rx.try_recv() {
                self.stdin_turns_since_event = 0;
                return Some(non_stdin);
            }
        }
        if timer_due {
            self.stdin_turns_since_timer = 0;
            return Some(ClientLoopEvent::Timer);
        }
        None
    }

    fn note_event(&mut self, event: &ClientLoopEvent, event_pending: bool, timer_overdue: bool) {
        if matches!(event, ClientLoopEvent::Timer) {
            self.stdin_turns_since_timer = 0;
            if !event_pending {
                self.stdin_turns_since_event = 0;
            }
        } else if is_stdin_event(event) {
            if event_pending {
                self.stdin_turns_since_event += 1;
            } else {
                self.stdin_turns_since_event = 0;
            }
            if timer_overdue {
                self.stdin_turns_since_timer += 1;
            } else {
                self.stdin_turns_since_timer = 0;
            }
        } else {
            self.stdin_turns_since_event = 0;
            if !timer_overdue {
                self.stdin_turns_since_timer = 0;
            }
        }
    }
}

async fn next_stdin_or_select(
    deferred_stdin: &mut Option<ClientLoopEvent>,
    stdin_rx: &mut crate::utils::perf::queue::Receiver<ClientLoopEvent>,
    stdin_open: &mut bool,
    event_rx: &mut crate::utils::perf::queue::Receiver<ClientLoopEvent>,
    timer_deadline: std::time::Instant,
    fairness: &mut StdinFairness,
) -> ClientLoopEvent {
    if let Some(due) = fairness.poll_due_non_stdin(event_rx, timer_deadline) {
        return due;
    }
    // Always drain a deferred stdin event (e.g. PixelMouse preserved during a
    // previous burst) before reading newer stdin frames so ordering is exact
    // and the deferred slot is never overwritten.
    if let Some(queued) = deferred_stdin.take() {
        fairness.note_event(
            &queued,
            event_rx.len() > 0,
            std::time::Instant::now() >= timer_deadline,
        );
        return queued;
    }
    let selected =
        select_next_client_event(stdin_rx, stdin_open, event_rx, timer_deadline, fairness).await;
    if is_stdin_event(&selected) {
        coalesce_stdin_burst(selected, stdin_rx, deferred_stdin)
    } else {
        selected
    }
}

async fn select_next_client_event(
    stdin_rx: &mut crate::utils::perf::queue::Receiver<ClientLoopEvent>,
    stdin_open: &mut bool,
    event_rx: &mut crate::utils::perf::queue::Receiver<ClientLoopEvent>,
    timer_deadline: std::time::Instant,
    fairness: &mut StdinFairness,
) -> ClientLoopEvent {
    if let Some(due) = fairness.poll_due_non_stdin(event_rx, timer_deadline) {
        return due;
    }
    let event = tokio::select! {
        biased;
        ev = stdin_rx.recv(), if *stdin_open => match ev {
            Some(event) => event,
            None => {
                *stdin_open = false;
                ClientLoopEvent::Timer
            }
        },
        _ = tokio::time::sleep_until(timer_deadline.into()) => ClientLoopEvent::Timer,
        ev = event_rx.recv() => ev.unwrap_or(ClientLoopEvent::Timer),
    };
    fairness.note_event(
        &event,
        event_rx.len() > 0,
        std::time::Instant::now() >= timer_deadline,
    );
    event
}

fn is_stdin_event(event: &ClientLoopEvent) -> bool {
    match event {
        #[cfg(unix)]
        ClientLoopEvent::StdinInput(_)
        | ClientLoopEvent::StdinInputFrames(_)
        | ClientLoopEvent::PixelMouse(_, _) => true,
        #[cfg(windows)]
        ClientLoopEvent::StdinEvents(_) => true,
        _ => false,
    }
}

/// Coalesces immediately-ready consecutive stdin events into one batch so a
/// fast typing burst composes a single frame instead of one frame per byte.
/// On Unix, each already-framed byte chunk stays separate so a timed-out
/// Escape frame never merges with the next key into an Alt shortcut.
fn coalesce_stdin_burst(
    first: ClientLoopEvent,
    stdin_rx: &mut crate::utils::perf::queue::Receiver<ClientLoopEvent>,
    deferred: &mut Option<ClientLoopEvent>,
) -> ClientLoopEvent {
    const MAX_COALESCED_CHUNKS: usize = 64;
    match first {
        #[cfg(unix)]
        ClientLoopEvent::StdinInput(first_chunk) => {
            let mut frames = vec![first_chunk];
            for _ in 0..MAX_COALESCED_CHUNKS {
                match stdin_rx.try_recv() {
                    Ok(ClientLoopEvent::StdinInput(more)) => frames.push(more),
                    Ok(other) => {
                        *deferred = Some(other);
                        break;
                    }
                    Err(_) => break,
                }
            }
            if frames.len() == 1 {
                ClientLoopEvent::StdinInput(frames.pop().unwrap_or_default())
            } else {
                ClientLoopEvent::StdinInputFrames(frames)
            }
        }
        #[cfg(windows)]
        ClientLoopEvent::StdinEvents(mut events) => {
            for _ in 0..MAX_COALESCED_CHUNKS {
                match stdin_rx.try_recv() {
                    Ok(ClientLoopEvent::StdinEvents(more)) => events.extend(more),
                    Ok(other) => {
                        *deferred = Some(other);
                        break;
                    }
                    Err(_) => break,
                }
            }
            ClientLoopEvent::StdinEvents(events)
        }
        other => other,
    }
}

#[derive(Clone, Copy)]
struct InitialClientGeometry {
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
    pixel_geometry_exact: bool,
}

struct ClientLoopDriver {
    // Disconnect before releasing the shell, as the original loop locals did.
    write_stream: endpoint::ServerConnection,
    endpoint_commands: endpoint_commands::EndpointCommands,
    host_sgr_pixels_active: Arc<AtomicBool>,
    #[cfg(unix)]
    reported_cell_size: Arc<AtomicU64>,
    host_mouse_capture_active: Arc<AtomicBool>,
    state: ClientState,
    #[cfg(unix)]
    will_query_host_cell_size: bool,
    /// Identifies the reader whose events belong to the active connection.
    connection_id: u64,
    resize_settle_deadline: Option<std::time::Instant>,
}

const RESIZE_SETTLE_DELAY: Duration = Duration::from_millis(220);

fn start_client_loop(
    initial: Option<(LocalStream, handshake::HandshakeResult)>,
    geometry: InitialClientGeometry,
    should_quit: &Arc<AtomicBool>,
    input_lifecycle: ClientInputLifecycle,
    config: ClientLoopConfig,
    event_tx: &crate::utils::perf::queue::Sender<ClientLoopEvent>,
    stdin_tx: crate::utils::perf::queue::Sender<ClientLoopEvent>,
) -> Result<ClientLoopDriver, ClientError> {
    let pixel_geometry_fallback = config.pixel_geometry_fallback;
    let (mut state, stdin_quit) = initial_client_state(config, input_lifecycle, geometry)?;
    let host_mouse_capture_active = Arc::new(AtomicBool::new(state.mouse_capture_active));
    // Cell size reported by the host terminal, packed as width<<32 | height.
    // Zero means the host has not reported one.
    let reported_cell_size = Arc::new(AtomicU64::new(0));
    let host_sgr_pixels_active = Arc::new(AtomicBool::new(false));
    let endpoint_commands = endpoint_commands::EndpointCommands::default();
    let cell_size_query = start_host_readers(
        &state,
        geometry,
        should_quit,
        stdin_quit,
        pixel_geometry_fallback,
        event_tx,
        stdin_tx,
        &host_mouse_capture_active,
        &reported_cell_size,
        &host_sgr_pixels_active,
    );
    #[cfg(windows)]
    let _ = cell_size_query; // Windows parses host geometry in its stdin reader.
    let (stream, handshake) = initial.expect("connected client");
    if let Some(shell) = state.shell.as_mut() {
        shell.set_bus_server_build(handshake.server.as_ref());
    }
    let max_frame_size = if state.kitty_graphics_enabled {
        MAX_GRAPHICS_FRAME_SIZE
    } else {
        crate::protocol::wire::MAX_FRAME_SIZE
    };
    let transport = start_endpoint_transport(stream, (), event_tx, max_frame_size, 0)?;
    let mut write_stream = endpoint::ServerConnection::new(transport);
    if state.shell.is_some() {
        write_stream
            .send(&ClientMessage::ClientShellFocus { focused: true })
            .map_err(ClientError::ConnectionLost)?;
    }

    if state.shell.is_some() {
        crate::client::restart::record_ready(handshake.server.as_ref());
    }
    Ok(ClientLoopDriver {
        state,
        write_stream,
        endpoint_commands,
        host_mouse_capture_active,
        #[cfg(unix)]
        reported_cell_size,
        host_sgr_pixels_active,
        #[cfg(unix)]
        will_query_host_cell_size: cell_size_query,
        connection_id: 0,
        resize_settle_deadline: None,
    })
}

fn initial_client_state(
    config: ClientLoopConfig,
    input_lifecycle: ClientInputLifecycle,
    geometry: InitialClientGeometry,
) -> Result<(ClientState, Arc<AtomicBool>), ClientError> {
    let _ = config.mouse_scroll_lines;
    let draw_host_cursor = should_draw_host_cursor(config.host_cursor);
    let mut state = ClientState {
        output: crate::client::host_terminal::output::TerminalOutput::start()
            .map_err(ClientError::HostOutput)?,
        mouse_capture_active: config.mouse_capture_active,
        endpoint_mouse_capture_requested: false,
        endpoint_sgr_pixels_requested: false,
        host_palette_query_pending: input_lifecycle.host_palette_query_pending,
        host_palette_query_progress: input_lifecycle.host_palette_query_progress,
        shell_mouse_capture_preference: config.mouse_capture_active,
        pane_keyboard_report_all: false,
        keyboard_report_all_active: false,
        reported_size: (geometry.cols, geometry.rows),
        reported_cell_size: (geometry.cell_width_px, geometry.cell_height_px),
        sound_config: config.sound_config,
        kitty_graphics_enabled: config.kitty_graphics_enabled,
        pixel_geometry_enabled: config.pixel_geometry_enabled,
        pixel_geometry_exact: geometry.pixel_geometry_exact,
        redraw_on_focus_gained: config.redraw_on_focus_gained,
        repaint_pending: false,
        draw_host_cursor,
        detached_process_children: Vec::new(),
        shell: config.shell_config.map(shell::ClientShellState::new),
    };
    if let Some(shell) = state.shell.as_mut() {
        shell
            .start_bus(&state.sound_config)
            .map_err(|error| ClientError::ConnectionFailed(io::Error::other(error)))?;
        shell.set_graphics_cell_size(geometry.cell_width_px, geometry.cell_height_px);
        shell.set_bus_kitty_graphics(state.kitty_graphics_enabled);
    }
    Ok((state, input_lifecycle.reader_should_quit))
}

fn start_host_readers(
    state: &ClientState,
    geometry: InitialClientGeometry,
    should_quit: &Arc<AtomicBool>,
    stdin_quit: Arc<AtomicBool>,
    pixel_geometry_fallback: bool,
    event_tx: &crate::utils::perf::queue::Sender<ClientLoopEvent>,
    stdin_tx: crate::utils::perf::queue::Sender<ClientLoopEvent>,
    host_mouse_capture_active: &Arc<AtomicBool>,
    reported_cell_size: &Arc<AtomicU64>,
    host_sgr_pixels_active: &Arc<AtomicBool>,
) -> bool {
    let InitialClientGeometry {
        cols,
        rows,
        cell_width_px: initial_cell_width_px,
        cell_height_px: initial_cell_height_px,
        pixel_geometry_exact: initial_pixel_geometry_exact,
    } = geometry;
    // Spawn the stdin reader thread.
    let will_query_host_terminal_theme = should_query_host_terminal_theme();
    // Terminals behind ConPTY report no pixel size through the ioctl, so ask the
    // host terminal directly instead of falling back to an assumed cell size.
    let will_query_host_cell_size = host_cell_size_query_required(state.kitty_graphics_enabled);

    let stdin_mouse_capture_active = host_mouse_capture_active.clone();
    let stdin_sgr_pixels_active = host_sgr_pixels_active.clone();
    let stdin_host_palette_query_pending = state.host_palette_query_pending.clone();
    let stdin_host_palette_query_progress = state.host_palette_query_progress.clone();
    std::thread::spawn(move || {
        input::stdin_reader_loop(
            stdin_tx,
            &stdin_quit,
            will_query_host_terminal_theme,
            will_query_host_cell_size,
            stdin_host_palette_query_pending,
            stdin_host_palette_query_progress,
            stdin_mouse_capture_active,
            stdin_sgr_pixels_active,
        );
    });

    if will_query_host_terminal_theme {
        query_host_terminal_theme(
            &state.host_palette_query_pending,
            &state.host_palette_query_progress,
        );
        #[cfg(not(windows))]
        if state.shell.is_some() {
            query_host_terminal_appearance();
        }
    }

    if will_query_host_cell_size {
        query_host_cell_size();
    }

    // Spawn the resize poller thread.
    let resize_quit = should_quit.clone();
    let resize_tx = event_tx.clone();
    let resize_cell_size = reported_cell_size.clone();
    let pixel_geometry_enabled = state.pixel_geometry_enabled;
    std::thread::spawn(move || {
        resize_poll_loop(
            resize_tx,
            cols,
            rows,
            initial_cell_width_px,
            initial_cell_height_px,
            initial_pixel_geometry_exact,
            pixel_geometry_enabled,
            pixel_geometry_fallback,
            &resize_cell_size,
            &resize_quit,
        );
    });

    will_query_host_cell_size
}

impl ClientLoopDriver {
    fn handle_event(
        &mut self,
        event: ClientLoopEvent,
        now: std::time::Instant,
        client_timer: &mut timer::ClientLoopTimer,
    ) -> Result<bool, ClientError> {
        self.state.check_output().map_err(ClientError::HostOutput)?;
        match event {
            #[cfg(unix)]
            ClientLoopEvent::StdinInput(data) => {
                let events = crate::protocol::keys::host::parse_raw_input_bytes_sync(&data);
                if self.state.shell.is_some() && self.will_query_host_cell_size {
                    if let Some((width_px, height_px)) = reported_cell_size_from_events(&events) {
                        store_reported_cell_size(&self.reported_cell_size, width_px, height_px);
                    }
                }
                return self.apply_shell_input(|shell| shell.handle_raw_events(events));
            }
            #[cfg(unix)]
            ClientLoopEvent::StdinInputFrames(frames) => {
                let mut events = Vec::new();
                for frame in &frames {
                    events.extend(crate::protocol::keys::host::parse_raw_input_bytes_sync(
                        frame,
                    ));
                }
                if self.state.shell.is_some() && self.will_query_host_cell_size {
                    if let Some((width_px, height_px)) = reported_cell_size_from_events(&events) {
                        store_reported_cell_size(&self.reported_cell_size, width_px, height_px);
                    }
                }
                return self.apply_shell_input(|shell| shell.handle_raw_events(events));
            }
            #[cfg(unix)]
            ClientLoopEvent::PixelMouse(data, geometry) => {
                return self.apply_shell_input(|shell| shell.handle_pixel_mouse(&data, geometry));
            }
            #[cfg(windows)]
            ClientLoopEvent::StdinEvents(events) => {
                return self.apply_shell_input(|shell| shell.handle_client_events(&events));
            }
            ClientLoopEvent::TerminalUnavailable(err) => {
                info!(err = %err, "client terminal unavailable; detaching");
                let _ = write_to_server(&mut self.write_stream, &ClientMessage::Detach);
                return Ok(true);
            }
            ClientLoopEvent::Resize(
                cols,
                rows,
                cell_width_px,
                cell_height_px,
                pixel_geometry_exact,
            ) => {
                self.resize(
                    cols,
                    rows,
                    cell_width_px,
                    cell_height_px,
                    pixel_geometry_exact,
                )?;
                if self.state.shell.is_some() {
                    self.resize_settle_deadline = Some(now + RESIZE_SETTLE_DELAY);
                }
            }
            ClientLoopEvent::ServerMessage {
                connection_id,
                message,
                payload_bytes,
            } => {
                if connection_id != self.connection_id {
                    return Ok(false);
                }
                let (variant, phase) = perf::message_tag(&message);
                let _message =
                    crate::utils::perf::operation::message_enter(variant, phase, payload_bytes);
                if self.write_stream.is_connected() {
                    return server_messages::handle_server_message(
                        message,
                        &mut self.state,
                        &mut self.write_stream,
                        &mut self.endpoint_commands,
                        &self.host_mouse_capture_active,
                        &self.host_sgr_pixels_active,
                    );
                }
            }
            ClientLoopEvent::ServerDisconnected { connection_id } => {
                if connection_id == self.connection_id {
                    self.write_stream.fail(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "connection was lost",
                    ));
                }
            }
            ClientLoopEvent::Timer => {
                client_timer.fired();
                return self.tick(now);
            }
        }
        Ok(false)
    }

    fn apply_shell_input(
        &mut self,
        input: impl FnOnce(&mut shell::ClientShellState) -> shell::ClientShellInput,
    ) -> Result<bool, ClientError> {
        let Some(shell) = self.state.shell.as_mut() else {
            return Ok(false);
        };
        let (cols, rows) = self.state.reported_size;
        let previous_size = shell.surface_size(cols, rows);
        let mut outcome = input(shell);
        if previous_size != shell.surface_size(cols, rows) {
            // Settings changes alter the pane geometry without a host resize.
            shell.invalidate_pane_surface();
            outcome.resize = true;
        }
        let frame = outcome
            .repaint
            .then(|| {
                perf::UI_LOOP.relabel("compose");
                let _compose = perf::COMPOSE.start();
                shell.compose(self.state.reported_size.0, self.state.reported_size.1)
            })
            .flatten();
        finish_client_shell_input(
            &mut self.state,
            outcome,
            frame,
            &mut self.write_stream,
            &mut self.endpoint_commands,
        )
    }

    fn resize(
        &mut self,
        new_cols: u16,
        new_rows: u16,
        cell_width_px: u32,
        cell_height_px: u32,
        pixel_geometry_exact: bool,
    ) -> Result<(), ClientError> {
        let state = &mut self.state;
        let host_sgr_pixels_active = &self.host_sgr_pixels_active;
        let write_stream = &mut self.write_stream;
        if !pixel_geometry_exact && host_sgr_pixels_active.load(Ordering::Acquire) {
            set_mouse_capture(state.mouse_capture_active, false)
                .map_err(ClientError::HostOutput)?;
            host_sgr_pixels_active.store(false, Ordering::Release);
        }
        state.reported_size = (new_cols, new_rows);
        state.reported_cell_size = (cell_width_px, cell_height_px);
        state.pixel_geometry_exact = pixel_geometry_exact;
        // Resizing invalidates both the host-side blit baseline and pane hit geometry.
        // The next frame clears the screen even at an unchanged size: the host
        // may show cells from the resize that no frame drew.
        state.output.invalidate();
        state.request_repaint();
        if let Some(shell) = state.shell.as_mut() {
            shell.set_graphics_cell_size(cell_width_px, cell_height_px);
            shell.invalidate_pane_surface();
        }
        let msg = if let Some(shell) = &state.shell {
            client_shell_resize_message(
                shell,
                new_cols,
                new_rows,
                cell_width_px,
                cell_height_px,
                pixel_geometry_exact,
            )
        } else {
            ClientMessage::Resize {
                cols: new_cols,
                rows: new_rows,
                cell_width_px,
                cell_height_px,
                pixel_mouse: pixel_geometry_exact,
            }
        };
        if let Err(e) = write_to_server(write_stream, &msg) {
            return Err(ClientError::ConnectionLost(e));
        }
        // The Bus view draws locally, so show it at the new size now
        // instead of keeping the old width until the next event.
        let frame = state
            .shell
            .as_mut()
            .filter(|shell| shell.has_bus())
            .and_then(|shell| shell.compose(new_cols, new_rows));
        if let Some(frame) = frame {
            state.present_frame(frame);
        }
        Ok(())
    }

    fn tick(&mut self, now: std::time::Instant) -> Result<bool, ClientError> {
        let state = &mut self.state;
        let write_stream = &mut self.write_stream;
        state
            .detached_process_children
            .retain_mut(|child| child.try_wait().ok().flatten().is_none());
        if let Some(error) = write_stream.take_failure() {
            warn!(error = %error, "server connection failed");
            return Err(ClientError::ConnectionLost(error));
        }

        if self.state.shell.is_none() {
            return Ok(false);
        }
        let resize_settled = self
            .resize_settle_deadline
            .is_some_and(|deadline| now >= deadline);
        if resize_settled {
            self.resize_settle_deadline = None;
            self.state.output.invalidate();
            self.state.request_repaint();
        }
        let expired = self.endpoint_commands.expire(now);
        self.apply_shell_input(|shell| {
            let mut outcome = shell.tick_selection_autoscroll(now);
            outcome.repaint |= resize_settled || shell.compose_deferred;
            if shell.editor_pending && !crate::client::host_terminal::output::busy() {
                shell.editor_pending = false;
                outcome.actions.push(shell::ClientShellAction::EditComposer);
            }
            outcome.repaint |= shell.tick_bus(&mut outcome);
            outcome.detach |= shell.bus_exit_ready();
            if let Some(expired) = expired {
                let (repaint, actions) = shell.handle_endpoint_result(
                    &expired.boot_id,
                    &expired.request_id,
                    expired.result,
                );
                outcome.repaint |= repaint;
                outcome.actions.extend(actions);
            }
            outcome.repaint |= shell.tick_copy_feedback(now);
            outcome.repaint |= perf::OVERLAY.tick(
                now,
                crate::utils::perf::context(),
                shell.bus.as_ref().map(|bus| &bus.snapshot.state),
            );
            outcome
        })
    }
}
