use super::*;

#[test]
fn coalesce_preserves_oldest_read_timestamp_and_worst_stages() {
    let base = Instant::now();
    let older = InputTrace {
        read_at: base,
        queue_us: 12_000,
        handle_us: 500,
        compose_us: 2_000,
        present_us: 300,
        deferred_by_output_busy: false,
        present_queued_at: base + Duration::from_millis(15),
    };
    let newer = InputTrace {
        read_at: base + Duration::from_millis(20),
        queue_us: 4_000,
        handle_us: 1_500,
        compose_us: 1_000,
        present_us: 700,
        deferred_by_output_busy: false,
        present_queued_at: base + Duration::from_millis(25),
    };
    let merged = InputTrace::coalesce(older, newer);
    assert_eq!(merged.read_at, older.read_at);
    assert_eq!(merged.present_queued_at, older.present_queued_at);
    assert_eq!(merged.queue_us, 12_000);
    assert_eq!(merged.handle_us, 1_500);
    assert_eq!(merged.compose_us, 2_000);
    assert_eq!(merged.present_us, 700);
}

#[test]
fn classifier_distinguishes_all_five_causes_deterministically() {
    // 1. ui_loop_blocked: queue dominates and matches recent slow UI stage.
    assert_eq!(
        classify_slow_input(&SlowInputStages {
            e2e_ms: 540.0,
            queue_ms: 515.0,
            handle_ms: 0.5,
            compose_ms: 18.0,
            present_ms: 1.5,
            output_ms: 5.0,
            deferred_by_output_busy: false,
            last_slow_ui_ms: Some(510.0),
            watchdog_lag_ms: 4.0,
        }),
        SlowInputCause::UiLoopBlocked
    );

    // 2. render_bound: compose + present dominates while writer was idle (e.g. snapshot wait).
    assert_eq!(
        classify_slow_input(&SlowInputStages {
            e2e_ms: 120.0,
            queue_ms: 5.0,
            handle_ms: 1.0,
            compose_ms: 95.0,
            present_ms: 14.0,
            output_ms: 5.0,
            deferred_by_output_busy: false,
            last_slow_ui_ms: None,
            watchdog_lag_ms: 2.0,
        }),
        SlowInputCause::RenderBound
    );

    // 2b. terminal_output_bound: compose waited specifically because host-output was busy.
    assert_eq!(
        classify_slow_input(&SlowInputStages {
            e2e_ms: 150.0,
            queue_ms: 5.0,
            handle_ms: 1.0,
            compose_ms: 140.0,
            present_ms: 1.0,
            output_ms: 3.0,
            deferred_by_output_busy: true,
            last_slow_ui_ms: None,
            watchdog_lag_ms: 2.0,
        }),
        SlowInputCause::TerminalOutputBound
    );

    // 3. terminal_output_bound: stdout flush/write dominates.
    assert_eq!(
        classify_slow_input(&SlowInputStages {
            e2e_ms: 90.0,
            queue_ms: 3.0,
            handle_ms: 1.0,
            compose_ms: 4.0,
            present_ms: 1.0,
            output_ms: 81.0,
            deferred_by_output_busy: false,
            last_slow_ui_ms: None,
            watchdog_lag_ms: 3.0,
        }),
        SlowInputCause::TerminalOutputBound
    );

    // 4. host_cpu_starved: watchdog_lag_ms >= 50ms with no dominant UI stall.
    assert_eq!(
        classify_slow_input(&SlowInputStages {
            e2e_ms: 160.0,
            queue_ms: 50.0,
            handle_ms: 30.0,
            compose_ms: 40.0,
            present_ms: 10.0,
            output_ms: 30.0,
            deferred_by_output_busy: false,
            last_slow_ui_ms: None,
            watchdog_lag_ms: 85.0,
        }),
        SlowInputCause::HostCpuStarved
    );

    // 5. input_handler_bound: handle_ms dominates.
    assert_eq!(
        classify_slow_input(&SlowInputStages {
            e2e_ms: 80.0,
            queue_ms: 2.0,
            handle_ms: 70.0,
            compose_ms: 4.0,
            present_ms: 1.0,
            output_ms: 3.0,
            deferred_by_output_busy: false,
            last_slow_ui_ms: None,
            watchdog_lag_ms: 1.0,
        }),
        SlowInputCause::InputHandlerBound
    );
}
