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
fn select_prioritizes_stdin_over_overdue_timer_and_coalesces_typing_burst() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        let (stdin_tx, mut stdin_rx) = crate::utils::perf::queue::channel::<ClientLoopEvent>(16);
        let (event_tx, mut event_rx) = crate::utils::perf::queue::channel::<ClientLoopEvent>(16);
        let mut stdin_open = true;

        // Seed both a ready server event and an already-overdue timer deadline,
        // plus 3 consecutive stdin chunks.
        event_tx
            .try_send(ClientLoopEvent::Resize(100, 30, 8, 16, true))
            .unwrap();
        stdin_tx
            .try_send(ClientLoopEvent::StdinInput(b"a".to_vec()))
            .unwrap();
        stdin_tx
            .try_send(ClientLoopEvent::StdinInput(b"b".to_vec()))
            .unwrap();
        stdin_tx
            .try_send(ClientLoopEvent::StdinInput(b"c".to_vec()))
            .unwrap();

        let overdue = Instant::now() - Duration::from_millis(50);
        let mut fairness = StdinFairness::default();
        let first = select_next_client_event(
            &mut stdin_rx,
            &mut stdin_open,
            &mut event_rx,
            overdue,
            &mut fairness,
        )
        .await;
        let mut deferred = None;
        let coalesced = coalesce_stdin_burst(first, &mut stdin_rx, &mut deferred);
        assert!(deferred.is_none());
        match coalesced {
            ClientLoopEvent::StdinInputFrames(frames) => {
                assert_eq!(
                    frames,
                    vec![b"a".to_vec(), b"b".to_vec(), b"c".to_vec()],
                    "stdin must win over overdue timer and preserve frame boundaries across burst chunks"
                );
            }
            _ => panic!("expected StdinInputFrames ahead of overdue timer"),
        }

        // With stdin drained, overdue timer fires next before non-stdin events.
        let next = select_next_client_event(
            &mut stdin_rx,
            &mut stdin_open,
            &mut event_rx,
            overdue,
            &mut fairness,
        )
        .await;
        assert!(matches!(next, ClientLoopEvent::Timer));
    });
}

#[cfg(unix)]
#[test]
fn timed_out_escape_stays_separate_from_the_next_printable_key() {
    use crate::protocol::keys::host::{parse_raw_input_bytes_sync, RawInputByteFramer};
    let mut framer = RawInputByteFramer::for_host_input();
    assert!(framer.push(b"\x1b").is_empty());
    let escaped = framer.flush_timeout().pop().expect("framed Escape");
    let next = framer.push(b"b").pop().expect("framed printable b");
    let mut expected = parse_raw_input_bytes_sync(&escaped);
    expected.extend(parse_raw_input_bytes_sync(&next));

    let (tx, mut rx) = crate::utils::perf::queue::channel(8);
    tx.try_send(ClientLoopEvent::StdinInput(next)).unwrap();
    let mut deferred = None;
    let first = coalesce_stdin_burst(ClientLoopEvent::StdinInput(escaped), &mut rx, &mut deferred);
    let mut actual = Vec::new();
    for event in std::iter::once(first)
        .chain(deferred)
        .chain(std::iter::from_fn(|| rx.try_recv().ok()))
    {
        match event {
            ClientLoopEvent::StdinInput(bytes) => {
                actual.extend(parse_raw_input_bytes_sync(&bytes));
            }
            ClientLoopEvent::StdinInputFrames(frames) => {
                for frame in frames {
                    actual.extend(parse_raw_input_bytes_sync(&frame));
                }
            }
            _ => {}
        }
    }
    assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
}

#[cfg(unix)]
#[test]
fn a_ready_server_disconnect_is_serviced_during_continuous_input() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (stdin, mut stdin_rx) = crate::utils::perf::queue::channel(2);
        let (server, mut server_rx) = crate::utils::perf::queue::channel(2);
        server
            .try_send(ClientLoopEvent::ServerDisconnected { connection_id: 0 })
            .unwrap();
        let mut opened = true;
        let mut fairness = StdinFairness::default();
        let mut serviced = false;
        for _ in 0..256 {
            let _ = stdin.try_send(ClientLoopEvent::StdinInput(b"x".to_vec()));
            let event = select_next_client_event(
                &mut stdin_rx,
                &mut opened,
                &mut server_rx,
                Instant::now() + Duration::from_secs(1),
                &mut fairness,
            )
            .await;
            if matches!(event, ClientLoopEvent::ServerDisconnected { .. }) {
                serviced = true;
                break;
            }
        }
        assert!(
            serviced,
            "disconnect was still queued after 256 ready input turns"
        );
    });
}

#[cfg(unix)]
#[test]
fn an_overdue_timer_progresses_with_both_input_queues_ready() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (stdin, mut stdin_rx) = crate::utils::perf::queue::channel(2);
        let (server, mut server_rx) = crate::utils::perf::queue::channel(2);
        let deadline = Instant::now() - Duration::from_millis(5);
        let (mut opened, mut deferred, mut fairness) = (true, None, StdinFairness::default());
        let (mut inputs, mut updates, mut timers) = (0, 0, 0);
        for _ in 0..45 {
            let _ = stdin.try_send(ClientLoopEvent::StdinInput(b"x".to_vec()));
            let _ = server.try_send(ClientLoopEvent::Resize(100, 30, 8, 16, true));
            match next_stdin_or_select(
                &mut deferred,
                &mut stdin_rx,
                &mut opened,
                &mut server_rx,
                deadline,
                &mut fairness,
            )
            .await
            {
                ClientLoopEvent::Timer => timers += 1,
                ClientLoopEvent::Resize(..) => updates += 1,
                ClientLoopEvent::StdinInput(_) | ClientLoopEvent::StdinInputFrames(_) => {
                    inputs += 1
                }
                _ => unreachable!(),
            }
        }
        assert!(inputs > 0 && updates > 0);
        assert!(
            timers > 0,
            "{inputs} input turns, {updates} server updates, {timers} timers on an overdue deadline"
        );
    });
}

#[cfg(unix)]
#[test]
fn a_deferred_mouse_press_precedes_later_keyboard_and_mouse_input() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (stdin, mut stdin_rx) = crate::utils::perf::queue::channel(8);
        let (_server, mut server_rx) = crate::utils::perf::queue::channel(2);
        let deadline = Instant::now() + Duration::from_secs(2);
        let (mut opened, mut deferred, mut fairness) = (true, None, StdinFairness::default());
        let geometry = crate::protocol::keys::mouse::HostGeometry::new(80, 24, 800, 480).unwrap();
        for _ in 0..7 {
            stdin
                .try_send(ClientLoopEvent::StdinInput(b"x".to_vec()))
                .unwrap();
            assert!(matches!(
                next_stdin_or_select(
                    &mut deferred,
                    &mut stdin_rx,
                    &mut opened,
                    &mut server_rx,
                    deadline,
                    &mut fairness,
                )
                .await,
                ClientLoopEvent::StdinInput(_)
            ));
        }
        let press = b"\x1b[<0;20;20M".to_vec();
        let release = b"\x1b[<0;20;20m".to_vec();
        stdin
            .try_send(ClientLoopEvent::StdinInput(b"a".to_vec()))
            .unwrap();
        stdin
            .try_send(ClientLoopEvent::PixelMouse(press.clone(), geometry))
            .unwrap();
        stdin
            .try_send(ClientLoopEvent::StdinInput(b"b".to_vec()))
            .unwrap();
        stdin
            .try_send(ClientLoopEvent::PixelMouse(release.clone(), geometry))
            .unwrap();
        let mut seen = Vec::new();
        for _ in 0..2 {
            let event = next_stdin_or_select(
                &mut deferred,
                &mut stdin_rx,
                &mut opened,
                &mut server_rx,
                deadline,
                &mut fairness,
            )
            .await;
            match event {
                ClientLoopEvent::StdinInput(bytes) | ClientLoopEvent::PixelMouse(bytes, _) => {
                    seen.push(bytes);
                }
                _ => panic!("expected a keyboard or mouse event"),
            }
        }
        let buffered = if let Some(ClientLoopEvent::PixelMouse(bytes, _)) = deferred {
            Some(bytes)
        } else {
            None
        };
        assert_eq!(
            seen,
            vec![b"a".to_vec(), press],
            "later buffered mouse event {buffered:?}, release {release:?}"
        );
    });
}

#[cfg(unix)]
fn server_title_update() -> ClientLoopEvent {
    ClientLoopEvent::ServerMessage {
        connection_id: 0,
        message: Box::new(crate::protocol::wire::ServerMessage::WindowTitle {
            title: Some("build".into()),
        }),
        payload_bytes: 5,
    }
}

#[cfg(unix)]
#[tokio::test]
async fn first_key_after_server_only_traffic_precedes_a_newly_due_timer() {
    let (keys, mut stdin) = crate::utils::perf::queue::channel(2);
    let (updates, mut server) = crate::utils::perf::queue::channel(2);
    let (mut deferred, mut open, mut fairness) = (None, true, StdinFairness::default());
    let deadline = Instant::now() + Duration::from_millis(50);
    for _ in 0..12 {
        updates.try_send(server_title_update()).unwrap();
        let event = next_stdin_or_select(
            &mut deferred,
            &mut stdin,
            &mut open,
            &mut server,
            deadline,
            &mut fairness,
        )
        .await;
        assert!(matches!(event, ClientLoopEvent::ServerMessage { .. }));
    }
    keys.try_send(ClientLoopEvent::StdinInput(b"k".to_vec()))
        .unwrap();
    tokio::time::sleep_until(deadline.into()).await;
    let first = next_stdin_or_select(
        &mut deferred,
        &mut stdin,
        &mut open,
        &mut server,
        deadline,
        &mut fairness,
    )
    .await;
    assert_eq!(
        perf::event_stage(&first),
        "stdin_input",
        "first key after server-only traffic"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn first_key_after_idle_ticks_precedes_a_new_server_frame() {
    let (keys, mut stdin) = crate::utils::perf::queue::channel(2);
    let (updates, mut server) = crate::utils::perf::queue::channel(2);
    let (mut deferred, mut open, mut fairness) = (None, true, StdinFairness::default());
    for _ in 0..12 {
        let event = next_stdin_or_select(
            &mut deferred,
            &mut stdin,
            &mut open,
            &mut server,
            Instant::now(),
            &mut fairness,
        )
        .await;
        assert!(matches!(event, ClientLoopEvent::Timer));
    }
    keys.try_send(ClientLoopEvent::StdinInput(b"k".to_vec()))
        .unwrap();
    updates.try_send(server_title_update()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(1);
    let first = next_stdin_or_select(
        &mut deferred,
        &mut stdin,
        &mut open,
        &mut server,
        deadline,
        &mut fairness,
    )
    .await;
    assert_eq!(
        perf::event_stage(&first),
        "stdin_input",
        "first key after timer-only idle"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn successive_valid_pastes_stay_within_the_pane_message_budget() {
    use crate::protocol::keys::host::RawInputByteFramer;
    use crate::protocol::wire::{ClientPaneInputEvent, MAX_INPUT_PAYLOAD};

    let (mut driver, sent) = driver(80);
    let shell = driver.state.shell.as_mut().unwrap();
    shell.bus = None;
    shell.set_snapshot(Box::new(crate::client::compositor::tests::snapshot()));
    let mut timer = timer::ClientLoopTimer::new();
    let paste_size = 600 * 1024;
    let mut framer = RawInputByteFramer::for_host_input();
    let mut frames = Vec::new();
    for character in ["a", "b"] {
        let paste = format!("\x1b[200~{}\x1b[201~", character.repeat(paste_size));
        frames.extend(framer.push(paste.as_bytes()));
    }
    assert_eq!(frames.len(), 2);
    let message_sizes = || {
        sent.lock()
            .unwrap()
            .drain(..)
            .filter_map(|message| {
                let ClientMessage::ClientShellPaneInput { events, .. } = message else {
                    return None;
                };
                Some(
                    events
                        .into_iter()
                        .map(|event| match event {
                            ClientPaneInputEvent::Paste(text) => text.len(),
                            _ => panic!("expected a pane paste"),
                        })
                        .sum::<usize>(),
                )
            })
            .collect::<Vec<_>>()
    };
    for frame in &frames {
        driver
            .handle_event(
                ClientLoopEvent::StdinInput(frame.clone()),
                Instant::now(),
                &mut timer,
            )
            .unwrap();
    }
    assert_eq!(
        message_sizes(),
        [paste_size, paste_size],
        "individual paste frames"
    );

    let (keys, mut stdin) = crate::utils::perf::queue::channel(4);
    let (_updates, mut server) = crate::utils::perf::queue::channel(2);
    for frame in frames {
        keys.try_send(ClientLoopEvent::StdinInput(frame)).unwrap();
    }
    let (mut deferred, mut open, mut fairness) = (None, true, StdinFairness::default());
    while stdin.len() > 0 || deferred.is_some() {
        let event = next_stdin_or_select(
            &mut deferred,
            &mut stdin,
            &mut open,
            &mut server,
            Instant::now() + Duration::from_secs(1),
            &mut fairness,
        )
        .await;
        driver
            .handle_event(event, Instant::now(), &mut timer)
            .unwrap();
    }
    let sizes = message_sizes();
    assert_eq!(sizes.iter().sum::<usize>(), 2 * paste_size);
    assert!(
        sizes.iter().all(|size| *size <= MAX_INPUT_PAYLOAD),
        "coalesced pane message sizes {sizes:?} exceed {MAX_INPUT_PAYLOAD} bytes"
    );
}

#[test]
fn push_target_event_splits_pane_batches_at_server_event_count_limit() {
    use crate::protocol::wire::{ClientPaneInputEvent, MAX_INPUT_EVENT_BATCH};

    let mut outcome = shell::ClientShellInput::default();
    let total = MAX_INPUT_EVENT_BATCH + 5;
    for _ in 0..total {
        shell::push_target_event(
            shell::ClientInputTarget::Pane("pane-1".into()),
            ClientPaneInputEvent::TextCommit("a".into()),
            &mut outcome,
        );
    }
    let counts = outcome
        .requests
        .into_iter()
        .map(|message| match message {
            ClientMessage::ClientShellPaneInput { events, .. } => events.len(),
            other => panic!("unexpected message: {other:?}"),
        })
        .collect::<Vec<_>>();
    assert_eq!(counts, vec![MAX_INPUT_EVENT_BATCH, 5]);
}

#[cfg(unix)]
#[tokio::test]
async fn first_key_after_spaced_typing_precedes_a_new_server_frame() {
    let (keys, mut stdin) = crate::utils::perf::queue::channel(2);
    let (updates, mut server) = crate::utils::perf::queue::channel(2);
    let (mut deferred, mut open, mut fairness) = (None, true, StdinFairness::default());
    let future = Instant::now() + Duration::from_secs(60);

    for byte in b"schedule" {
        keys.try_send(ClientLoopEvent::StdinInput(vec![*byte]))
            .unwrap();
        let typed = next_stdin_or_select(
            &mut deferred,
            &mut stdin,
            &mut open,
            &mut server,
            future,
            &mut fairness,
        )
        .await;
        assert!(matches!(typed, ClientLoopEvent::StdinInput(bytes) if bytes == [*byte]));

        // Both queues remain empty through the normal idle timer interval.
        let idle_deadline = Instant::now() + Duration::from_millis(20);
        let idle = next_stdin_or_select(
            &mut deferred,
            &mut stdin,
            &mut open,
            &mut server,
            idle_deadline,
            &mut fairness,
        )
        .await;
        assert!(matches!(idle, ClientLoopEvent::Timer));
    }

    keys.try_send(ClientLoopEvent::StdinInput(b"k".to_vec()))
        .unwrap();
    updates.try_send(server_title_update()).unwrap();
    let next = next_stdin_or_select(
        &mut deferred,
        &mut stdin,
        &mut open,
        &mut server,
        future,
        &mut fairness,
    )
    .await;
    assert_eq!(
        perf::event_stage(&next),
        "stdin_input",
        "first key after spaced typing"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn first_key_after_uncontested_typing_precedes_a_newly_due_timer() {
    let (keys, mut stdin) = crate::utils::perf::queue::channel(2);
    let (_updates, mut server) = crate::utils::perf::queue::channel(2);
    let (mut deferred, mut open, mut fairness) = (None, true, StdinFairness::default());
    let deadline = Instant::now() + Duration::from_millis(50);

    for byte in b"schedule" {
        keys.try_send(ClientLoopEvent::StdinInput(vec![*byte]))
            .unwrap();
        let typed = next_stdin_or_select(
            &mut deferred,
            &mut stdin,
            &mut open,
            &mut server,
            deadline,
            &mut fairness,
        )
        .await;
        assert!(matches!(typed, ClientLoopEvent::StdinInput(bytes) if bytes == [*byte]));
    }

    tokio::time::sleep_until(deadline.into()).await;
    keys.try_send(ClientLoopEvent::StdinInput(b"k".to_vec()))
        .unwrap();
    let next = next_stdin_or_select(
        &mut deferred,
        &mut stdin,
        &mut open,
        &mut server,
        deadline,
        &mut fairness,
    )
    .await;
    assert_eq!(
        perf::event_stage(&next),
        "stdin_input",
        "first key when timer only just became due"
    );
}

#[test]
fn push_target_event_resets_batch_tracking_across_interleaved_non_pane_request() {
    use crate::protocol::wire::ClientPaneInputEvent;

    let mut outcome = shell::ClientShellInput::default();
    shell::push_target_event(
        shell::ClientInputTarget::Pane("pane-1".into()),
        ClientPaneInputEvent::Paste("a".repeat(600 * 1024)),
        &mut outcome,
    );
    outcome
        .requests
        .push(ClientMessage::ClientShellFocus { focused: true });
    shell::push_target_event(
        shell::ClientInputTarget::Pane("pane-1".into()),
        ClientPaneInputEvent::Paste("b".repeat(600 * 1024)),
        &mut outcome,
    );
    shell::push_target_event(
        shell::ClientInputTarget::Pane("pane-1".into()),
        ClientPaneInputEvent::TextCommit("c".into()),
        &mut outcome,
    );
    assert_eq!(outcome.requests.len(), 3);
    assert!(matches!(
        &outcome.requests[0],
        ClientMessage::ClientShellPaneInput { events, .. } if events.len() == 1
    ));
    assert!(matches!(
        &outcome.requests[1],
        ClientMessage::ClientShellFocus { focused: true }
    ));
    assert!(matches!(
        &outcome.requests[2],
        ClientMessage::ClientShellPaneInput { events, .. } if events.len() == 2
    ));
}
