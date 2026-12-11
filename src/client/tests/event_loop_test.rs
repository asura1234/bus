use super::*;
use crate::messaging::{
    coordinator::{BusEvent, BusSnapshot},
    model::BusState,
    prefs::settings::BusSettings,
};
use std::sync::Mutex;
use std::time::Instant;

#[cfg(feature = "dev-tools")]
#[path = "footer_version_test.rs"]
mod footer_version;

struct RecordingTransport(Arc<Mutex<Vec<ClientMessage>>>);

impl endpoint::EndpointTransport for RecordingTransport {
    fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
        self.0.lock().unwrap().push(message.clone());
        Ok(())
    }
}

fn driver(cols: u16) -> (ClientLoopDriver, Arc<Mutex<Vec<ClientMessage>>>) {
    let mut rooms = BusState::default();
    rooms.create_room("width").unwrap();
    let mut shell = shell::ClientShellState::new(shell::ClientShellConfig::from_config(
        &crate::utils::config::Config::default(),
    ));
    shell.bus = Some(crate::client::rooms::BusUi::new(Arc::new(BusSnapshot {
        state: rooms,
        revision: 0,
        last_command_id: 0,
        error: None,
    })));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let state = ClientState {
        output: crate::client::host_terminal::output::TerminalOutput::start().unwrap(),
        mouse_capture_active: false,
        endpoint_mouse_capture_requested: false,
        endpoint_sgr_pixels_requested: false,
        host_palette_query_pending: Arc::default(),
        host_palette_query_progress: Arc::default(),
        shell_mouse_capture_preference: false,
        pane_keyboard_report_all: false,
        keyboard_report_all_active: false,
        reported_size: (cols, 40),
        reported_cell_size: (8, 16),
        sound_config: crate::utils::config::SoundConfig::default(),
        kitty_graphics_enabled: false,
        pixel_geometry_enabled: false,
        pixel_geometry_exact: true,
        redraw_on_focus_gained: false,
        repaint_pending: false,
        draw_host_cursor: false,
        detached_process_children: Vec::new(),
        shell: Some(shell),
    };
    (
        ClientLoopDriver {
            write_stream: endpoint::ServerConnection::new(RecordingTransport(sent.clone())),
            endpoint_commands: endpoint_commands::EndpointCommands::default(),
            host_sgr_pixels_active: Arc::default(),
            #[cfg(unix)]
            reported_cell_size: Arc::default(),
            host_mouse_capture_active: Arc::default(),
            state,
            #[cfg(unix)]
            will_query_host_cell_size: false,
            connection_id: 0,
            resize_settle_deadline: None,
        },
        sent,
    )
}

fn receive_width(driver: &mut ClientLoopDriver, width: u16) {
    driver
        .apply_shell_input(|shell| {
            shell
                .bus
                .as_mut()
                .unwrap()
                .receive_event(BusEvent::SettingsChanged(BusSettings {
                    sidebar_width: width,
                    ..Default::default()
                }));
            shell::ClientShellInput::default()
        })
        .unwrap();
}

#[test]
fn resize_burst_clears_once_after_the_last_resize_without_keyboard_input() {
    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let capture = Capture::default();
    let (mut driver, _) = driver(120);
    driver.state.output =
        crate::client::host_terminal::output::TerminalOutput::with_writer(capture.clone()).unwrap();
    let _route = driver.state.output.route();
    let mut timer = timer::ClientLoopTimer::new();
    let start = Instant::now();
    for (elapsed, cols) in [(0, 112), (140, 120)] {
        driver
            .handle_event(
                ClientLoopEvent::Resize(cols, 40, 8, 16, true),
                start + Duration::from_millis(elapsed),
                &mut timer,
            )
            .unwrap();
        driver.state.output.wait_idle();
    }
    capture.0.lock().unwrap().clear();

    for (elapsed, expected_clears) in [(250, 0), (400, 1), (700, 1)] {
        driver
            .handle_event(
                ClientLoopEvent::Timer,
                start + Duration::from_millis(elapsed),
                &mut timer,
            )
            .unwrap();
        driver.state.output.wait_idle();
        let bytes = capture.0.lock().unwrap();
        let clear = b"\x1b[H\x1b[J";
        assert_eq!(
            bytes
                .windows(clear.len())
                .filter(|part| *part == clear)
                .count(),
            expected_clears,
            "at {elapsed}ms"
        );
    }
}

#[test]
fn sidebar_width_change_sends_the_new_surface_geometry_to_the_server() {
    let (mut driver, sent) = driver(120);
    receive_width(&mut driver, 40);
    let messages = sent.lock().unwrap().clone();
    assert!(
        matches!(
            messages.as_slice(),
            [ClientMessage::ClientShellResize {
                surface_size,
                cell_width_px: 8,
                cell_height_px: 16,
                pixel_mouse: true,
            }] if surface_size.cols == 80 && surface_size.rows == 40
        ),
        "the live width change must resize the server's panes: {messages:?}"
    );
    receive_width(&mut driver, 40);
    assert_eq!(
        sent.lock().unwrap().len(),
        1,
        "an unchanged width sends no resize"
    );
    receive_width(&mut driver, 20);
    assert!(matches!(sent.lock().unwrap().last(),
        Some(ClientMessage::ClientShellResize { surface_size, .. }) if surface_size.cols == 100));
}

#[test]
fn sidebar_width_change_clamped_to_the_same_geometry_sends_no_resize() {
    let (mut driver, sent) = driver(80);
    receive_width(&mut driver, 60);
    assert!(
        sent.lock().unwrap().is_empty(),
        "both widths render at 26 columns"
    );
}

#[cfg(unix)]
#[path = "slow_terminal_test.rs"]
mod slow_terminal;

#[test]
fn a_shutdown_queued_by_the_replaced_connection_does_not_end_the_client() {
    let (mut driver, _) = driver(80);
    driver.connection_id = 1;
    let mut timer = timer::ClientLoopTimer::new();
    let result = driver.handle_event(
        ClientLoopEvent::ServerMessage {
            connection_id: 0,
            message: Box::new(crate::protocol::wire::ServerMessage::ServerShutdown {
                reason: Some("old server is shutting down".into()),
            }),
            payload_bytes: 0,
        },
        std::time::Instant::now(),
        &mut timer,
    );
    assert!(
        matches!(result, Ok(false)),
        "a queued shutdown from the replaced connection must not close the new connection: {result:?}"
    );
    assert!(driver.write_stream.is_connected());
}

#[test]
fn a_disconnect_from_the_replacement_is_not_mistaken_for_the_old_reader() {
    let (mut driver, _) = driver(80);
    driver.connection_id = 1;
    let mut timer = timer::ClientLoopTimer::new();
    driver
        .handle_event(
            ClientLoopEvent::ServerDisconnected { connection_id: 1 },
            std::time::Instant::now(),
            &mut timer,
        )
        .unwrap();
    assert!(
        !driver.write_stream.is_connected(),
        "a disconnect from the active replacement must close its connection"
    );
}

#[cfg(unix)]
#[test]
fn focus_in_does_not_record_keystroke_and_deferred_key_records_once_on_next_paint() {
    use std::sync::{Condvar, Mutex};
    let _serial = crate::client::perf::input_trace::TEST_LOCK
        .lock()
        .unwrap_or_else(|p| p.into_inner());

    struct BlockingWriter(
        Arc<(Mutex<bool>, Condvar)>,
        Option<std::sync::mpsc::Sender<()>>,
    );
    impl io::Write for BlockingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if let Some(tx) = self.1.take() {
                let _ = tx.send(());
            }
            let mut open = self.0 .0.lock().unwrap();
            while !*open {
                open = self.0 .1.wait(open).unwrap();
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let (mut driver, _) = driver(80);
    driver.state.redraw_on_focus_gained = true;
    driver.state.output =
        crate::client::host_terminal::output::TerminalOutput::with_writer(io::sink()).unwrap();
    let _route = driver.state.output.route();
    let mut timer = timer::ClientLoopTimer::new();

    // Drain any prior global samples.
    let _ = crate::client::perf::input_trace::INPUT_E2E.take();
    let _ = crate::client::perf::input_trace::INPUT_QUEUE.take();

    // Focus-in (CSI I) must emit zero keystroke samples.
    driver
        .handle_event(
            ClientLoopEvent::StdinInput {
                data: b"\x1b[I".to_vec(),
                read_at: Instant::now(),
            },
            Instant::now(),
            &mut timer,
        )
        .unwrap();
    driver.state.output.wait_idle();
    assert!(crate::client::perf::input_trace::INPUT_QUEUE
        .take()
        .is_none());
    assert!(crate::client::perf::input_trace::INPUT_E2E.take().is_none());

    // Now block host output so composition defers when typing 'x'.
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let (entered_tx, entered_rx) = std::sync::mpsc::channel();
    driver.state.output = crate::client::host_terminal::output::TerminalOutput::with_writer(
        BlockingWriter(gate.clone(), Some(entered_tx)),
    )
    .unwrap();
    let _route2 = driver.state.output.route();
    // Kick off a blocking frame so output::busy() is true.
    let seed = driver
        .state
        .shell
        .as_mut()
        .unwrap()
        .compose(80, 40)
        .unwrap();
    driver.state.present_frame(seed);
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();

    // Type 'x' while output is busy: compose defers, trace retained with deferred_by_output_busy=true.
    let _ = crate::client::perf::input_trace::INPUT_COMPOSE.take();
    let _ = crate::client::perf::input_trace::INPUT_OUTPUT.take();
    driver
        .handle_event(
            ClientLoopEvent::StdinInput {
                data: b"x".to_vec(),
                read_at: Instant::now() - Duration::from_millis(5),
            },
            Instant::now(),
            &mut timer,
        )
        .unwrap();
    let pending = driver
        .state
        .shell
        .as_ref()
        .unwrap()
        .pending_input_trace
        .expect("deferred trace retained");
    assert!(pending.deferred_by_output_busy);

    // Hold output backpressure for 60ms: compose_ms measures input_done..compose_done,
    // while output_ms stays strictly admission..flush (<25ms).
    std::thread::sleep(Duration::from_millis(60));
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    driver.state.output.wait_idle();
    driver
        .handle_event(ClientLoopEvent::Timer, Instant::now(), &mut timer)
        .unwrap();
    driver.state.output.wait_idle();
    assert!(driver
        .state
        .shell
        .as_ref()
        .unwrap()
        .pending_input_trace
        .is_none());
    let e2e = crate::client::perf::input_trace::INPUT_E2E
        .take()
        .expect("deferred keystroke emitted e2e sample");
    let comp = crate::client::perf::input_trace::INPUT_COMPOSE
        .take()
        .expect("deferred compose sample");
    let out = crate::client::perf::input_trace::INPUT_OUTPUT
        .take()
        .expect("deferred output sample");
    assert_eq!(e2e.count, 1);
    assert!(
        comp.max_us >= 50_000,
        "compose_ms must span input_done..compose_done (>=50ms), got {comp:?}"
    );
    assert!(
        out.max_us < 25_000,
        "output_ms must measure only admission..flush (<25ms), got {out:?}"
    );

    // Subsequent unrelated repaint must emit zero additional e2e samples.
    driver
        .handle_event(ClientLoopEvent::Timer, Instant::now(), &mut timer)
        .unwrap();
    driver.state.output.wait_idle();
    assert!(crate::client::perf::input_trace::INPUT_E2E.take().is_none());

    // Resize arriving before the timer also paints and records a deferred keystroke once.
    *gate.0.lock().unwrap() = false;
    let (entered_tx2, entered_rx2) = std::sync::mpsc::channel();
    driver.state.output = crate::client::host_terminal::output::TerminalOutput::with_writer(
        BlockingWriter(gate.clone(), Some(entered_tx2)),
    )
    .unwrap();
    let _route3 = driver.state.output.route();
    let seed2 = driver
        .state
        .shell
        .as_mut()
        .unwrap()
        .compose(80, 40)
        .unwrap();
    driver.state.present_frame(seed2);
    entered_rx2.recv_timeout(Duration::from_secs(5)).unwrap();
    driver
        .handle_event(
            ClientLoopEvent::StdinInput {
                data: b"y".to_vec(),
                read_at: Instant::now() - Duration::from_millis(20),
            },
            Instant::now(),
            &mut timer,
        )
        .unwrap();
    *gate.0.lock().unwrap() = true;
    gate.1.notify_all();
    driver.state.output.wait_idle();
    driver
        .handle_event(
            ClientLoopEvent::Resize(82, 40, 8, 16, true),
            Instant::now(),
            &mut timer,
        )
        .unwrap();
    driver.state.output.wait_idle();
    assert!(driver
        .state
        .shell
        .as_ref()
        .unwrap()
        .pending_input_trace
        .is_none());
    let e2e2 = crate::client::perf::input_trace::INPUT_E2E
        .take()
        .expect("resize paint emitted deferred keystroke e2e sample");
    assert_eq!(e2e2.count, 1);
}
