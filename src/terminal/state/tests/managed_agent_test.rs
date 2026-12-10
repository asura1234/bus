#[test]
fn managed_agent_becomes_ready_when_detection_is_idle() {
    let mut terminal = test_terminal();
    let now = Instant::now();
    terminal.begin_managed_agent(
        "builder".into(),
        AgentKind::Claude,
        now,
        Duration::from_millis(1),
        Duration::from_secs(30),
    );
    terminal.set_detected_state(Some(AgentKind::Claude), AgentState::Idle);
    assert!(terminal.reconcile_managed_agent_at(now + Duration::from_millis(2), false));
    assert!(terminal.managed_agent_interactive_ready());
}

#[test]
fn staffing_codex_captured_startup_screen_confirms_native_readiness_without_a_session() {
    let legacy = "› Ask Codex to do anything\n  GPT-6.1-Sol xhigh · ~/work/libtv-app-prd-canvasbar\n  ? for shortcuts                       ⚠ 1 warning · f2 to view\n";
    let captured = include_str!("../../../../tests/fixtures/codex-startup/empty-footer-0.166.txt");
    for (screen, title) in [(legacy, "⠋ Codex"), (captured, "⠦ libtv-desktop")] {
        let mut terminal = test_terminal();
        let now = Instant::now();
        terminal.begin_managed_agent(
            "bus-r8259-a21848".into(),
            AgentKind::Codex,
            now,
            Duration::from_secs(3),
            Duration::from_secs(30),
        );
        let detection = crate::agents::detect_agent_with_launch_context(
            Some(AgentKind::Codex),
            screen,
            title,
            "",
            terminal.managed_agent_launch_pending(),
        );
        terminal.set_detected_state(Some(AgentKind::Codex), detection.state);
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(4), false);
        assert!(terminal.managed_agent_interactive_ready());
        assert!(!terminal.managed_agent_launch_pending());
        assert!(terminal.persisted_agent_session.is_none());
    }
}

#[test]
fn promptless_codex_keeps_its_startup_watch_until_the_deadline() {
    let mut terminal = test_terminal();
    let now = Instant::now();
    terminal.begin_managed_agent(
        "promptless".into(),
        AgentKind::Codex,
        now,
        Duration::from_secs(3),
        Duration::from_secs(30),
    );
    let detection = crate::agents::detect_agent_with_launch_context(
        Some(AgentKind::Codex),
        "BUS_QA% codex --no-daemon\n",
        "",
        "",
        terminal.managed_agent_launch_pending(),
    );
    terminal.set_detected_state(Some(AgentKind::Codex), detection.state);
    terminal.reconcile_managed_agent_at(now + Duration::from_secs(4), false);
    assert!(
        terminal.managed_agent_launch_pending(),
        "a promptless process must not lose its startup watchdog"
    );
    assert!(!terminal.managed_agent_interactive_ready());
    terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
    assert!(!terminal.managed_agent_interactive_ready());
    assert!(!terminal.managed_agent_launch_pending());
}

#[test]
fn accepted_session_start_confirms_startup_without_a_ready_screen_rule() {
    use crate::agents::resume::catalog::AgentSessionRef;

    for (kind, label, source) in [
        (AgentKind::Codex, "codex", "startup"),
        (AgentKind::Claude, "claude", "startup"),
        (AgentKind::Cursor, "cursor", "new"),
        (AgentKind::Grok, "grok", "new"),
        (AgentKind::Grok, "grok", "load"),
    ] {
        for state in [
            AgentState::Unknown,
            AgentState::Working,
            AgentState::Blocked,
        ] {
            let mut terminal = test_terminal();
            let now = Instant::now();
            terminal.begin_managed_agent(
                "fresh".into(),
                kind,
                now,
                Duration::from_secs(3),
                Duration::from_secs(30),
            );
            terminal.set_detected_state(Some(kind), state);
            terminal
                .set_agent_session_ref_for_session_start(
                    format!("herdr:{label}"),
                    label.into(),
                    AgentSessionRef::id("fresh-session"),
                    Some(1),
                    Some(source.into()),
                    &[],
                )
                .unwrap();
            terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
            assert!(
                terminal.managed_agent_interactive_ready(),
                "{label}: {state:?}"
            );
            assert!(!terminal.managed_agent_launch_pending());
            assert_eq!(terminal.state, state, "readiness must preserve activity");
        }
    }
}

#[test]
fn cached_or_identity_only_session_does_not_confirm_managed_startup() {
    use crate::agents::resume::catalog::{AgentSessionRef, PersistedAgentSession};

    for (cached, source, start_source) in [
        (true, "herdr:codex", Some("startup")),
        (false, "herdr:codex", None),
        (false, "custom", Some("startup")),
    ] {
        let mut terminal = test_terminal();
        let now = Instant::now();
        terminal.begin_managed_agent(
            "unconfirmed".into(),
            AgentKind::Codex,
            now,
            Duration::from_secs(3),
            Duration::from_secs(30),
        );
        terminal.set_detected_state(Some(AgentKind::Codex), AgentState::Unknown);
        if cached {
            terminal.set_persisted_agent_session(PersistedAgentSession {
                source: source.into(),
                agent: "codex".into(),
                session_ref: AgentSessionRef::id("cached-session").unwrap(),
            });
        } else {
            terminal
                .set_agent_session_ref_for_session_start(
                    source.into(),
                    "codex".into(),
                    AgentSessionRef::id("identity-only"),
                    Some(1),
                    start_source.map(str::to_string),
                    &[],
                )
                .unwrap();
        }
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(4), false);
        assert!(
            terminal.managed_agent_launch_pending(),
            "{cached}, {source}"
        );
        assert!(!terminal.managed_agent_interactive_ready());
    }
}

#[test]
fn codex_current_hook_review_keeps_managed_identity_while_waiting() {
    let _guard = crate::utils::config::test_config_env_lock().lock().unwrap();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(async {
            let screen = "Hooks need review\n3 hooks are new or changed.\n\
                Hooks can run outside the sandbox after you trust them.\n\n\
                › 1. Review hooks\n  2. Trust all and continue\n\
                  3. Continue without trusting (hooks won't run)\n\n\
                  enter confirm · esc skip\n";
            let (runtime, mut writes) =
                crate::terminal::TerminalRuntime::test_with_channel(120, 30);
            let mut terminal = test_terminal();
            terminal.bind_managed_launch_pending(runtime.managed_launch_pending_signal());
            let now = Instant::now();
            terminal.begin_managed_agent(
                "reviewing-hooks".into(),
                AgentKind::Codex,
                now,
                Duration::from_secs(3),
                Duration::from_secs(30),
            );
            runtime.test_process_pty_bytes(screen.replace('\n', "\r\n").as_bytes());
            let (detected_state, event) = runtime
                .test_scan_detection_event(Some(AgentKind::Codex), AgentState::Unknown)
                .await;
            match event.expect("runtime should publish the current hook controls") {
                crate::terminal::events::TerminalEvent::StateChanged {
                    agent,
                    state: state @ AgentState::Blocked,
                    visible_blocker: visible_blocker @ true,
                    process_exited,
                    exited_process,
                    observed_at,
                    ..
                } => {
                    assert_eq!(detected_state, state);
                    assert_eq!(agent, Some(AgentKind::Codex));
                    terminal.set_detected_state_with_screen_signals_at(
                        agent,
                        state,
                        visible_blocker,
                        process_exited,
                        exited_process,
                        observed_at,
                    );
                }
                other => panic!("runtime should publish a visible Blocked state: {other:?}"),
            }
            terminal.reconcile_managed_agent_at(now + Duration::from_secs(4), false);
            terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
            assert_eq!(terminal.agent_name.as_deref(), Some("reviewing-hooks"));
            assert!(terminal.managed_agent_launch_pending());
            assert!(!terminal.managed_agent_interactive_ready());
            assert!(writes.try_recv().is_err(), "detection should send no input");
        });
}

#[test]
fn managed_launch_signal_tracks_blocked_active_timeout_and_exit() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let mut terminal = test_terminal();
    let signal = Arc::new(AtomicBool::new(false));
    terminal.bind_managed_launch_pending(signal.clone());
    let now = Instant::now();
    terminal.begin_managed_agent(
        "builder".into(),
        AgentKind::Codex,
        now,
        Duration::from_secs(1),
        Duration::from_secs(30),
    );
    assert!(signal.load(Ordering::Acquire));
    terminal.set_detected_state(Some(AgentKind::Codex), AgentState::Blocked);
    terminal.reconcile_managed_agent_at(now + Duration::from_secs(2), false);
    assert!(
        signal.load(Ordering::Acquire),
        "a startup dialog keeps the launch window open"
    );
    terminal.set_detected_state(Some(AgentKind::Codex), AgentState::Idle);
    terminal.reconcile_managed_agent_at(now + Duration::from_secs(3), false);
    assert!(
        !signal.load(Ordering::Acquire),
        "interactive readiness closes the window"
    );
    let screen = "› Ask Codex to do anything\n  GPT-6.1-Sol xhigh · /repo\n  ? for shortcuts\n";
    assert_eq!(
        crate::agents::detect_agent_with_launch_context(
            Some(AgentKind::Codex),
            screen,
            "⠋ Codex",
            "",
            signal.load(Ordering::Acquire)
        )
        .state,
        AgentState::Working
    );
    for process_exited in [false, true] {
        terminal.begin_managed_agent(
            "builder".into(),
            AgentKind::Codex,
            now,
            Duration::from_secs(1),
            Duration::from_secs(30),
        );
        assert!(signal.load(Ordering::Acquire));
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), process_exited);
        assert!(
            signal.load(Ordering::Acquire) != process_exited,
            "only exit closes startup detection; timeout retains readiness gating"
        );
    }
    terminal.begin_managed_agent(
        "builder".into(),
        AgentKind::Codex,
        now,
        Duration::from_secs(1),
        Duration::from_secs(30),
    );
    terminal.clear_agent_name();
    assert!(!signal.load(Ordering::Acquire));
    terminal.restore_managed_agent("resumed".into(), AgentKind::Codex);
    assert!(
        !signal.load(Ordering::Acquire),
        "an already-active restore is not a pending launch"
    );
}

#[test]
fn bus_adopted_session_report_does_not_confirm_managed_startup() {
    use crate::agents::resume::catalog::AgentSessionRef;

    for (kind, label) in [
        (AgentKind::Codex, "codex"),
        (AgentKind::Claude, "claude"),
        (AgentKind::Cursor, "cursor"),
    ] {
        let mut terminal = test_terminal();
        let now = Instant::now();
        terminal.begin_managed_agent(
            "adopted".into(),
            kind,
            now,
            Duration::from_secs(3),
            Duration::from_secs(30),
        );
        // What the coordinator's report_adopted_session sends right after
        // AgentStarted on recovery or resume: no seq, no reporter process.
        terminal
            .set_agent_session_ref_for_session_start(
                format!("herdr:{label}"),
                label.into(),
                AgentSessionRef::id("saved-session"),
                None,
                Some("resume".into()),
                &[],
            )
            .unwrap();
        assert!(
            terminal.managed_agent_launch_pending(),
            "{label}: a Bus-synthesized cached-session report is not provider readiness"
        );
        assert!(!terminal.managed_agent_interactive_ready(), "{label}");
    }
}

#[test]
fn resumed_cursor_confirms_readiness_only_after_its_composer_appears() {
    let _guard = crate::utils::config::test_config_env_lock().lock().unwrap();
    let mut terminal = test_terminal();
    let now = Instant::now();
    terminal.begin_managed_agent(
        "resumed-cursor".into(),
        AgentKind::Cursor,
        now,
        Duration::from_secs(3),
        Duration::from_secs(30),
    );
    terminal
        .set_agent_session_ref_for_session_start(
            "herdr:cursor".into(),
            "cursor".into(),
            crate::agents::resume::catalog::AgentSessionRef::id("saved-session"),
            None,
            Some("resume".into()),
            &[],
        )
        .unwrap();
    assert!(terminal.managed_agent_launch_pending());
    let screen = " → Add a follow-up\n\n  Grok 4.7 256K High  Run Everything\n  /workspace\n";
    let detection = crate::agents::detect_agent_with_launch_context(
        Some(AgentKind::Cursor),
        screen,
        "",
        "",
        terminal.managed_agent_launch_pending(),
    );
    assert!(detection.visible_idle);
    terminal.set_detected_state(Some(AgentKind::Cursor), detection.state);
    terminal.reconcile_managed_agent_at(now + Duration::from_secs(4), false);
    assert!(terminal.managed_agent_interactive_ready());
    assert!(!terminal.managed_agent_launch_pending());
    assert_eq!(
        terminal
            .persisted_agent_session
            .as_ref()
            .unwrap()
            .session_ref
            .value,
        "saved-session"
    );
}
#[test]
fn grok_saved_identity_is_not_ready_before_the_resume_process_starts() {
    for kind in [AgentKind::Grok, AgentKind::Claude] {
        let mut terminal = test_terminal();
        terminal.restore_managed_agent("restored".into(), kind);
        terminal.pending_agent_resume_plan =
            Some(crate::agents::resume::catalog::AgentResumePlan {
                agent: crate::agents::agent_label(kind).into(),
                argv: vec!["not-started".into()],
                dedupe_key: "saved-session".into(),
            });
        assert!(terminal.managed_agent_launch_pending());
        assert!(!terminal.managed_agent_interactive_ready());
        terminal.pending_agent_resume_plan = None;
        assert!(terminal.managed_agent_interactive_ready());
    }
}

#[test]
fn startup_timeout_retains_owned_identity_for_every_provider() {
    for kind in [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Cursor,
        AgentKind::Grok,
        AgentKind::Kimi,
    ] {
        for detected in [None, Some(kind)] {
            let mut terminal = test_terminal();
            let now = Instant::now();
            terminal.begin_managed_agent(
                "timed-out".into(),
                kind,
                now,
                Duration::ZERO,
                Duration::from_secs(30),
            );
            terminal.set_detected_state(detected, AgentState::Unknown);
            assert!(terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false));
            assert_eq!(
                terminal.agent_name.as_deref(),
                Some("timed-out"),
                "{kind:?}"
            );
            assert_eq!(terminal.managed_agent_kind(), Some(kind));
            assert!(!terminal.managed_agent_launch_pending());
            assert!(!terminal.managed_agent_interactive_ready());
            assert_eq!(terminal.next_managed_agent_deadline(), None);
            assert!(!terminal.reconcile_managed_agent_at(now + Duration::from_secs(32), false));
            terminal.set_detected_state(Some(kind), AgentState::Blocked);
            assert_eq!(terminal.agent_name.as_deref(), Some("timed-out"));
            assert!(!terminal.managed_agent_interactive_ready());
            terminal.set_detected_state(Some(kind), AgentState::Idle);
            terminal.reconcile_managed_agent_at(now + Duration::from_secs(33), false);
            assert!(
                terminal.managed_agent_interactive_ready(),
                "{kind:?}: late idle confirms startup"
            );
        }
    }
}

#[test]
fn startup_timeout_accepts_a_late_session_start_for_every_provider() {
    for kind in [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Cursor,
        AgentKind::Grok,
        AgentKind::Kimi,
    ] {
        let mut terminal = test_terminal();
        let now = Instant::now();
        terminal.begin_managed_agent(
            "late-hook".into(),
            kind,
            now,
            Duration::ZERO,
            Duration::from_secs(30),
        );
        terminal.set_detected_state(Some(kind), AgentState::Working);
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
        let label = crate::agents::agent_label(kind);
        terminal
            .set_agent_session_ref_for_session_start(
                format!("herdr:{label}"),
                label.into(),
                crate::agents::resume::catalog::AgentSessionRef::id("late-session"),
                Some(1),
                Some("startup".into()),
                &[],
            )
            .unwrap();
        assert_eq!(
            terminal.agent_name.as_deref(),
            Some("late-hook"),
            "{kind:?}"
        );
        assert!(terminal.managed_agent_interactive_ready(), "{kind:?}");
        assert_eq!(terminal.state, AgentState::Working);
    }
}

#[test]
fn startup_timeout_still_releases_exited_or_replaced_provider() {
    for exited in [false, true] {
        let mut terminal = test_terminal();
        let now = Instant::now();
        terminal.begin_managed_agent(
            "original".into(),
            AgentKind::Claude,
            now,
            Duration::ZERO,
            Duration::from_secs(30),
        );
        terminal.set_detected_state(Some(AgentKind::Claude), AgentState::Unknown);
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
        assert_eq!(terminal.agent_name.as_deref(), Some("original"));
        terminal.set_detected_state_with_visible_blocker(
            Some(if exited {
                AgentKind::Claude
            } else {
                AgentKind::Codex
            }),
            AgentState::Idle,
            false,
            exited,
        );
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(32), exited);
        assert!(terminal.agent_name.is_none());
        assert!(terminal.managed_agent_kind().is_none());
    }
}

#[test]
fn startup_timeout_ends_launching_without_disabling_late_startup_detection() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    for kind in [
        AgentKind::Claude,
        AgentKind::Codex,
        AgentKind::Cursor,
        AgentKind::Grok,
        AgentKind::Kimi,
    ] {
        let mut terminal = test_terminal();
        let signal = Arc::new(AtomicBool::new(false));
        terminal.bind_managed_launch_pending(signal.clone());
        let now = Instant::now();
        terminal.begin_managed_agent(
            "timed-out".into(),
            kind,
            now,
            Duration::ZERO,
            Duration::from_secs(30),
        );
        terminal.set_detected_state(Some(kind), AgentState::Unknown);
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
        assert!(
            signal.load(Ordering::Acquire),
            "{kind:?}: unmatched startup screens still need startup detection"
        );
        assert!(
            !terminal.managed_agent_launch_pending(),
            "{kind:?}: a timed-out launch must not remain launching"
        );
        assert_eq!(terminal.agent_name.as_deref(), Some("timed-out"));
        assert!(!terminal.managed_agent_interactive_ready());
        terminal.set_detected_state(Some(kind), AgentState::Idle);
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(32), false);
        assert!(terminal.managed_agent_interactive_ready());
        assert!(!signal.load(Ordering::Acquire));
    }
}
#[test]
fn ready_claude_replacement_does_not_become_a_startup_failure_on_exit() {
    let mut terminal = test_terminal();
    let now = Instant::now();
    terminal.begin_managed_agent(
        "bus-r1-a2".into(),
        crate::agents::AgentKind::Claude,
        now,
        Duration::ZERO,
        Duration::from_secs(5),
    );
    terminal.begin_native_resume("claude".into());
    terminal.begin_fresh_claude_resume("previous".into());
    terminal.confirm_managed_agent_session_start(crate::agents::AgentKind::Claude);
    assert!(terminal.managed_agent_interactive_ready());
    assert!(terminal.native_resume.is_none());
    assert!(terminal.confirmed_claude_replacement.is_some());
    assert!(terminal.reconcile_managed_agent_at(now, true));
    assert!(terminal.native_resume.is_none());
    assert!(terminal.confirmed_claude_replacement.is_none());
}
