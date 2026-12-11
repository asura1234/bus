use super::{
    api_session_kind, native_resume_is_empty_for_test, resume_argv_for_test,
    shell_command_from_argv, terminal_resume_identity_for_test, test_support,
};

#[cfg(unix)]
#[test]
fn grok_resume_binds_selected_alias_after_shell_startup() {
    use std::os::unix::fs::PermissionsExt;
    let scratch = crate::utils::test_temp::unique_temp_path("bus-grok-resume ' executable");
    std::fs::create_dir_all(&scratch).unwrap();
    let selected = scratch.join("grok");
    std::fs::write(
        &selected,
        "#!/bin/sh\nprintf 'selected|%s|' \"$GROK_HOME\"; printf '%s\\n' \"$@\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&selected, std::fs::Permissions::from_mode(0o700)).unwrap();
    let plan = crate::agents::resume::catalog::AgentResumePlan {
        agent: "grok".into(),
        argv: vec!["grok".into(), "--resume".into(), "saved-session".into()],
        dedupe_key: "grok-saved".into(),
    };
    let argv = resume_argv_for_test(
        &plan,
        vec![
            ("PATH".into(), scratch.to_str().unwrap().into()),
            (
                "GROK_HOME".into(),
                scratch.join("validated home").to_str().unwrap().into(),
            ),
        ],
        vec!["--fullscreen".into(), "literal $() argument".into()],
    )
    .unwrap();
    assert_eq!(argv[0], "/usr/bin/env");
    assert_eq!(argv[2], selected.to_str().unwrap());
    assert_eq!(plan.argv[0], "grok");
    let command = shell_command_from_argv(&argv);
    let output = std::process::Command::new("/bin/zsh")
        .args([
            "-f",
            "-c",
            &format!("export GROK_HOME=/shell/override\ngrok() {{ print shell-function-shadow; }}\n{command}"),
        ])
        .env("PATH", &scratch)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!(
            "selected|{}|--resume\nsaved-session\n--fullscreen\nliteral $() argument\n",
            scratch.join("validated home").display()
        )
    );
    std::fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn grok_resume_refuses_missing_or_relative_selected_executable() {
    let mut plan = crate::agents::resume::catalog::AgentResumePlan {
        agent: "grok".into(),
        argv: vec!["grok".into(), "--resume".into(), "saved-session".into()],
        dedupe_key: "grok-saved".into(),
    };
    assert!(resume_argv_for_test(
        &plan,
        vec![("BUS_LAUNCH_ID".into(), "owned".into())],
        Vec::new()
    )
    .is_err());
    let mut env = vec![
        ("PATH".into(), "relative:/bin".into()),
        ("GROK_HOME".into(), "/selected/home".into()),
    ];
    assert!(resume_argv_for_test(&plan, env.clone(), Vec::new()).is_err());
    env[0].1 = "/selected/bin:/bin".into();
    assert_eq!(
        resume_argv_for_test(&plan, env.clone(), Vec::new()).unwrap()[2],
        "/selected/bin/grok"
    );
    plan.argv[0] = "/unexpected/grok".into();
    assert!(resume_argv_for_test(&plan, env.clone(), Vec::new()).is_err());
    plan.agent = "codex".into();
    assert_eq!(
        resume_argv_for_test(&plan, env, Vec::new()).unwrap(),
        plan.argv
    );
}
#[cfg(unix)]
use super::{App, Rect};

#[test]
fn terminal_resume_facts_are_an_owned_snapshot_of_only_saved_identity() {
    let mut terminal = crate::terminal::TerminalState::new(
        crate::utils::ids::TerminalId::alloc(),
        std::env::temp_dir(),
    );
    let session = crate::agents::resume::catalog::PersistedAgentSession {
        source: "herdr:codex".into(),
        agent: "codex".into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("saved-session").unwrap(),
    };
    terminal.restore_managed_agent("bus-r1-a2".into(), crate::agents::AgentKind::Codex);
    terminal.set_persisted_agent_session(session.clone());
    let (agent_name, managed_agent, saved_session) = terminal_resume_identity_for_test(&terminal);
    terminal.clear_agent_runtime_identity_after_respawn();
    assert_eq!(agent_name.as_deref(), Some("bus-r1-a2"));
    assert_eq!(managed_agent.as_deref(), Some("codex"));
    assert_eq!(saved_session, Some(session));
}

#[test]
fn native_resume_entry_keeps_foreign_server_context_out_of_capture_validation() {
    let root = crate::utils::test_temp::unique_temp_path("bus-resume-foreign-context");
    let mut terminal =
        crate::terminal::TerminalState::new(crate::utils::ids::TerminalId::alloc(), root.clone());
    terminal.restore_managed_agent("bus-r1-a2".into(), crate::agents::AgentKind::Codex);
    let plan = crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: vec!["invalid-saved-plan".into()],
        dedupe_key: "invalid".into(),
    };
    for (data_root, session_name) in [(None, None), (Some(root.as_path()), Some("nested"))] {
        let _env = test_support::ProcessEnvironment::enter(data_root, session_name);
        assert!(native_resume_is_empty_for_test(&terminal, &plan, &root).unwrap());
    }
}

#[test]
fn api_session_kind_keeps_domain_id_and_path_serialized_spellings() {
    for kind in [
        crate::agents::resume::catalog::AgentSessionRefKind::Id,
        crate::agents::resume::catalog::AgentSessionRefKind::Path,
    ] {
        assert_eq!(
            serde_json::to_value(api_session_kind(kind)).unwrap(),
            serde_json::to_value(kind).unwrap()
        );
    }
}

#[cfg(unix)]
fn test_app() -> App {
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut config = crate::utils::config::Config::default();
    config.terminal.default_shell = "/bin/bash".into();
    config.terminal.shell_mode = crate::utils::config::ShellModeConfig::NonLogin;
    App::new(
        &config,
        crate::server::app::AppPolicy::TEST,
        None,
        api_rx,
        crate::server::api::EventHub::default(),
    )
}

#[cfg(unix)]
#[tokio::test]
async fn restored_provider_is_launching_until_the_resumed_process_is_confirmed() {
    let _env = test_support::ProcessEnvironment::enter(None, None);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("failed-resume");
    let pane = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane).unwrap().clone();
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(app.state.view.terminal_area);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    app.state.default_shell = "/bin/bash".into();
    let dir = crate::utils::test_temp::unique_temp_path("bus-failed-resume-cli");
    std::fs::create_dir_all(&dir).unwrap();
    let provider = dir.join("fake-claude.sh");
    std::fs::write(
        &provider,
        "printf 'No conversation found with session ID: missing\\n'\nexit 1\n",
    )
    .unwrap();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("saved-worker".into(), crate::agents::AgentKind::Claude);
    terminal.set_detected_state(
        Some(crate::agents::AgentKind::Claude),
        crate::agents::AgentState::Idle,
    );
    terminal.pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "claude".into(),
        argv: vec!["/bin/sh".into(), provider.to_string_lossy().into_owned()],
        dedupe_key: "rejected-resume".into(),
    });
    let info = app.collect_agent_infos().pop().unwrap();
    assert!(
        info.launch_pending,
        "a saved identity is not proof of a live process"
    );
    assert!(!info.interactive_ready);
    assert!(app.start_pending_agent_resumes(true));
    let info = app.collect_agent_infos().pop().unwrap();
    assert!(
        info.launch_pending,
        "typing --resume must use the normal launch guard"
    );
    assert!(!info.interactive_ready);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        app.drain_all_internal_events();
        let runtime = app.terminal_runtimes.get(&terminal_id).unwrap();
        if runtime
            .snapshot_history()
            .is_some_and(|text| text.contains("No conversation found with session ID: missing"))
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "fake resume did not run"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
fn long_running_test_argv() -> Vec<String> {
    vec!["/bin/sh".into(), "-c".into(), "sleep 5".into()]
}

#[cfg(unix)]
fn marker_resume_test_argv() -> Vec<String> {
    vec![
        "/bin/sh".into(),
        "-c".into(),
        "printf '%s' 'restored agent: shell quoted | marker'; sleep 5".into(),
    ]
}

#[cfg(unix)]
async fn finish_resume_preparation(app: &mut App) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app
        .agent_resumes_in_flight
        .values()
        .any(|phase| matches!(phase, super::AgentResumeInFlight::Preparing(_)))
    {
        assert!(
            std::time::Instant::now() < deadline,
            "resume preparation did not finish"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        app.start_pending_agent_resumes(true);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn invalid_bus_resume_context_does_not_launch_or_retry_and_keeps_session() {
    let root = crate::utils::test_temp::unique_temp_path("bus-resume-missing-context-test");
    let _env = test_support::ProcessEnvironment::enter(Some(&root), Some("bus"));
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("restored-bus");
    let terminal_id = workspace
        .terminal_id(workspace.tabs[0].root_pane)
        .cloned()
        .unwrap();
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    let session = crate::agents::resume::catalog::PersistedAgentSession {
        source: "herdr:codex".into(),
        agent: "codex".into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("missing-bus-session")
            .unwrap(),
    };
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("bus-r999-a999".into(), crate::agents::AgentKind::Codex);
    terminal.set_persisted_agent_session(session.clone());
    terminal.pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: marker_resume_test_argv(),
        dedupe_key: "test-untrusted-plan".into(),
    });

    app.start_pending_agent_resumes(true);
    finish_resume_preparation(&mut app).await;
    assert!(
        app.terminal_runtimes.get(&terminal_id).is_none(),
        "an owned Bus terminal must not resume without validated capture context"
    );
    assert!(
        !app.has_pending_agent_resumes(),
        "failed context must not trigger file I/O on subsequent layout ticks"
    );
    let terminal = &app.state.terminals[&terminal_id];
    assert_eq!(terminal.state, crate::agents::AgentState::Unknown);
    assert_eq!(terminal.persisted_agent_session, Some(session));
    assert_eq!(terminal.agent_name.as_deref(), Some("bus-r999-a999"));
    assert!(!app.start_pending_agent_resumes(true));
}

#[cfg(unix)]
#[tokio::test]
async fn pending_agent_resume_waits_for_host_theme_before_launch() {
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("restored");
    let pane_id = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    let pane_infos = workspace.tabs[0]
        .layout
        .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
    app.state.view.pane_infos = pane_infos;
    let terminal = app
        .state
        .terminals
        .get_mut(&terminal_id)
        .expect("test terminal should exist");
    terminal.pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: marker_resume_test_argv(),
        dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
    });

    assert!(!app.start_pending_agent_resumes(false));
    assert!(app.terminal_runtimes.get(&terminal_id).is_none());

    app.state.host_terminal_theme = crate::utils::theme::color::TerminalTheme {
        foreground: Some(crate::utils::theme::color::RgbColor {
            r: 220,
            g: 220,
            b: 220,
        }),
        background: Some(crate::utils::theme::color::RgbColor {
            r: 20,
            g: 20,
            b: 20,
        }),
        ..Default::default()
    };

    assert!(app.start_pending_agent_resumes(false));
    assert!(app.terminal_runtimes.get(&terminal_id).is_some());
    let terminal = app
        .state
        .terminals
        .get(&terminal_id)
        .expect("terminal should survive launch");
    assert!(terminal.pending_agent_resume_plan.is_none());
    assert!(!terminal.respawn_shell_on_exit);

    let runtime = app
        .terminal_runtimes
        .get(&terminal_id)
        .expect("pending resume should leave a shell runtime");
    let marker = "restored agent: shell quoted | marker";
    for _ in 0..20 {
        if runtime
            .snapshot_history()
            .is_some_and(|text| text.contains(marker))
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        runtime
            .snapshot_history()
            .expect("runtime should expose terminal history")
            .contains(marker),
        "deferred restore should inject the resume argv into the restored shell"
    );

    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pending_agent_resume_can_launch_after_theme_wait_expires() {
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("restored");
    let pane_id = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    app.state.view.pane_infos = workspace.tabs[0]
        .layout
        .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    app.state
        .terminals
        .get_mut(&terminal_id)
        .expect("test terminal should exist")
        .pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: long_running_test_argv(),
        dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
    });

    app.sync_pending_agent_resume_deadline(std::time::Instant::now());
    assert!(!app.start_pending_agent_resumes(false));
    assert!(app.start_pending_agent_resumes(true));
    assert!(app.terminal_runtimes.get(&terminal_id).is_some());

    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[cfg(not(windows))]
#[tokio::test]
async fn pending_agent_resume_launches_hidden_panes_with_current_terminal_area() {
    let mut app = test_app();
    let active_workspace = crate::server::workspaces::Workspace::test_new("active");
    let active_pane = active_workspace.tabs[0].root_pane;
    let active_terminal = active_workspace.terminal_id(active_pane).cloned().unwrap();
    let hidden_workspace = crate::server::workspaces::Workspace::test_new("hidden");
    let hidden_pane = hidden_workspace.tabs[0].root_pane;
    let hidden_terminal = hidden_workspace.terminal_id(hidden_pane).cloned().unwrap();
    app.state.view.pane_infos = active_workspace.tabs[0]
        .layout
        .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![active_workspace, hidden_workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    app.state.host_terminal_theme = crate::utils::theme::color::TerminalTheme {
        foreground: Some(crate::utils::theme::color::RgbColor {
            r: 220,
            g: 220,
            b: 220,
        }),
        background: Some(crate::utils::theme::color::RgbColor {
            r: 20,
            g: 20,
            b: 20,
        }),
        ..Default::default()
    };
    for terminal_id in [&active_terminal, &hidden_terminal] {
        app.state
            .terminals
            .get_mut(terminal_id)
            .expect("test terminal should exist")
            .pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
            agent: "codex".into(),
            argv: long_running_test_argv(),
            dedupe_key: format!("herdr:codex\0codex\0Id\0{terminal_id}"),
        });
    }
    app.pending_agent_resume_deadline =
        Some(std::time::Instant::now() - std::time::Duration::from_millis(1));

    assert!(app.start_pending_agent_resumes(false));
    assert!(app.terminal_runtimes.get(&active_terminal).is_some());
    assert!(app.terminal_runtimes.get(&hidden_terminal).is_some());
    assert!(
        app.pending_agent_resume_deadline.is_none(),
        "launched pending resumes should clear the wakeup deadline"
    );

    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[cfg(not(windows))]
#[tokio::test]
async fn pending_agent_resume_launches_inactive_tab_panes_with_current_terminal_area() {
    let mut app = test_app();
    let mut workspace = crate::server::workspaces::Workspace::test_new("tabs");
    let active_pane = workspace.tabs[0].root_pane;
    let inactive_tab = workspace.test_add_tab(Some("agents"));
    let inactive_pane = workspace.tabs[inactive_tab].root_pane;
    let inactive_terminal = workspace.tabs[inactive_tab]
        .terminal_id(inactive_pane)
        .cloned()
        .unwrap();
    app.state.view.pane_infos = workspace.tabs[0]
        .layout
        .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    assert!(app
        .state
        .workspaces
        .first()
        .and_then(|ws| ws.tabs[0].terminal_id(active_pane))
        .is_some());
    app.state.host_terminal_theme = crate::utils::theme::color::TerminalTheme {
        foreground: Some(crate::utils::theme::color::RgbColor {
            r: 220,
            g: 220,
            b: 220,
        }),
        background: Some(crate::utils::theme::color::RgbColor {
            r: 20,
            g: 20,
            b: 20,
        }),
        ..Default::default()
    };
    app.state
        .terminals
        .get_mut(&inactive_terminal)
        .expect("inactive tab terminal should exist")
        .pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: long_running_test_argv(),
        dedupe_key: "herdr:codex\0codex\0Id\0inactive-tab-session".into(),
    });

    assert!(app.start_pending_agent_resumes(false));
    assert!(app.terminal_runtimes.get(&inactive_terminal).is_some());
    assert!(
        app.state
            .terminals
            .get(&inactive_terminal)
            .expect("inactive tab terminal should still exist")
            .pending_agent_resume_plan
            .is_none(),
        "inactive tab restored panes should not wait for tab focus"
    );

    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[cfg(not(windows))]
#[tokio::test]
async fn pending_agent_resume_launches_zoom_hidden_active_tab_panes() {
    let mut app = test_app();
    let mut workspace = crate::server::workspaces::Workspace::test_new("zoomed");
    let hidden_pane = workspace.tabs[0].root_pane;
    let visible_pane = workspace.test_split(ratatui::layout::Direction::Horizontal);
    workspace.tabs[0].zoomed = true;
    let hidden_terminal = workspace.terminal_id(hidden_pane).cloned().unwrap();
    app.state.view.pane_infos = vec![crate::server::workspaces::layout::PaneInfo {
        id: visible_pane,
        rect: ratatui::layout::Rect::new(0, 0, 100, 30),
        inner_rect: ratatui::layout::Rect::new(1, 1, 98, 28),
        scrollbar_rect: None,
        borders: ratatui::widgets::Borders::ALL,
        is_focused: true,
    }];
    app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    app.state.host_terminal_theme = crate::utils::theme::color::TerminalTheme {
        foreground: Some(crate::utils::theme::color::RgbColor {
            r: 220,
            g: 220,
            b: 220,
        }),
        background: Some(crate::utils::theme::color::RgbColor {
            r: 20,
            g: 20,
            b: 20,
        }),
        ..Default::default()
    };
    app.state
        .terminals
        .get_mut(&hidden_terminal)
        .expect("hidden zoom pane terminal should exist")
        .pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: long_running_test_argv(),
        dedupe_key: "herdr:codex\0codex\0Id\0zoom-hidden-session".into(),
    });

    assert!(app.start_pending_agent_resumes(false));
    assert!(app.terminal_runtimes.get(&hidden_terminal).is_some());
    assert!(
        app.state
            .terminals
            .get(&hidden_terminal)
            .expect("hidden zoom pane terminal should still exist")
            .pending_agent_resume_plan
            .is_none(),
        "zoom-hidden restored panes should not wait for pane focus"
    );

    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[cfg(not(windows))]
#[tokio::test]
async fn pending_agent_resume_uses_current_terminal_area_for_background_panes() {
    let mut app = test_app();
    let previous_workspace = crate::server::workspaces::Workspace::test_new("previous");
    let previous_pane = previous_workspace.tabs[0].root_pane;
    let previous_terminal = previous_workspace
        .terminal_id(previous_pane)
        .cloned()
        .unwrap();
    let current_workspace = crate::server::workspaces::Workspace::test_new("current");
    app.state.view.pane_infos = previous_workspace.tabs[0]
        .layout
        .panes(ratatui::layout::Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 80, 24);
    app.state.workspaces = vec![previous_workspace, current_workspace];
    app.state.active = Some(1);
    app.state.ensure_test_terminals();
    app.state.host_terminal_theme = crate::utils::theme::color::TerminalTheme {
        foreground: Some(crate::utils::theme::color::RgbColor {
            r: 220,
            g: 220,
            b: 220,
        }),
        background: Some(crate::utils::theme::color::RgbColor {
            r: 20,
            g: 20,
            b: 20,
        }),
        ..Default::default()
    };
    app.state
        .terminals
        .get_mut(&previous_terminal)
        .expect("test terminal should exist")
        .pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: long_running_test_argv(),
        dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
    });

    app.sync_pending_agent_resume_deadline(std::time::Instant::now());
    assert!(app.pending_agent_resume_deadline.is_some());
    assert!(app.start_pending_agent_resumes(false));
    assert!(app.terminal_runtimes.get(&previous_terminal).is_some());
    assert!(
        app.state
            .terminals
            .get(&previous_terminal)
            .expect("previous terminal should still exist")
            .pending_agent_resume_plan
            .is_none(),
        "background restored panes should not wait for focus once terminal area is known"
    );

    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn pending_agent_resume_launches_with_inner_rect_size() {
    let mut app = test_app();
    let mut workspace = crate::server::workspaces::Workspace::test_new("split");
    let pane_id = workspace.test_split(ratatui::layout::Direction::Horizontal);
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    app.state.view.pane_infos = vec![crate::server::workspaces::layout::PaneInfo {
        id: pane_id,
        rect: ratatui::layout::Rect::new(0, 0, 100, 30),
        inner_rect: ratatui::layout::Rect::new(1, 1, 98, 28),
        scrollbar_rect: None,
        borders: ratatui::widgets::Borders::ALL,
        is_focused: true,
    }];
    app.state.view.terminal_area = ratatui::layout::Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    app.state.host_terminal_theme = crate::utils::theme::color::TerminalTheme {
        foreground: Some(crate::utils::theme::color::RgbColor {
            r: 220,
            g: 220,
            b: 220,
        }),
        background: Some(crate::utils::theme::color::RgbColor {
            r: 20,
            g: 20,
            b: 20,
        }),
        ..Default::default()
    };
    app.state
        .terminals
        .get_mut(&terminal_id)
        .expect("test terminal should exist")
        .pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "codex".into(),
        argv: long_running_test_argv(),
        dedupe_key: "herdr:codex\0codex\0Id\0codex-session".into(),
    });

    assert!(app.start_pending_agent_resumes(false));
    assert_eq!(
        app.terminal_runtimes
            .get(&terminal_id)
            .expect("pending resume should launch")
            .current_size(),
        (28, 98)
    );

    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[test]
fn shell_command_from_argv_quotes_resume_arguments() {
    let argv = vec![
        "claude".to_string(),
        "--resume".to_string(),
        "session with ' quote".to_string(),
    ];

    assert_eq!(
        shell_command_from_argv(&argv),
        "claude --resume 'session with '\\'' quote'"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn pending_agent_resume_shell_spawn_failure_keeps_saved_conversation() {
    let _env = test_support::ProcessEnvironment::enter(None, None);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("failed-resume-shell");
    let pane_id = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    let missing_shell = std::env::temp_dir().join(format!(
        "bus-missing-resume-shell-{}-{}",
        std::process::id(),
        crate::utils::time::now_ns()
    ));
    assert!(!missing_shell.exists());
    app.state.default_shell = missing_shell.to_string_lossy().into_owned();
    app.state.shell_mode = crate::utils::config::ShellModeConfig::Login;
    let session = crate::agents::resume::catalog::PersistedAgentSession {
        source: "herdr:codex".into(),
        agent: "codex".into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("recoverable-session")
            .unwrap(),
    };
    let plan =
        crate::agents::resume::catalog::plan(&session.source, &session.agent, &session.session_ref)
            .unwrap();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("saved-worker".into(), crate::agents::AgentKind::Codex);
    terminal.set_persisted_agent_session(session.clone());
    terminal.pending_agent_resume_plan = Some(plan);

    assert!(app.start_pending_agent_resumes(true));
    assert!(app.terminal_runtimes.get(&terminal_id).is_none());
    let terminal = &app.state.terminals[&terminal_id];
    assert_eq!(
        terminal.persisted_agent_session,
        Some(session),
        "a shell that never started must not erase the saved conversation"
    );
    assert_eq!(terminal.agent_name.as_deref(), Some("saved-worker"));
}

#[cfg(unix)]
#[tokio::test]
async fn a_restored_codex_resume_starts_its_terminal_runtime() {
    use std::os::unix::fs::PermissionsExt;
    let _env = test_support::ProcessEnvironment::enter(None, None);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("restored-runtime");
    let pane_id = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    // A shell that only swallows its input, so the resume command runs nothing.
    let dir = crate::utils::test_temp::unique_temp_path("bus-resume-swallowing-shell");
    std::fs::create_dir_all(&dir).unwrap();
    let shell = dir.join("sh");
    std::fs::write(&shell, "#!/bin/sh\nexec cat >/dev/null\n").unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.state.default_shell = shell.to_string_lossy().into_owned();
    app.state.shell_mode = crate::utils::config::ShellModeConfig::NonLogin;
    let session = crate::agents::resume::catalog::PersistedAgentSession {
        source: "herdr:codex".into(),
        agent: "codex".into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("saved-session").unwrap(),
    };
    let plan =
        crate::agents::resume::catalog::plan(&session.source, &session.agent, &session.session_ref)
            .unwrap();
    // As restore builds a pending managed agent: name and kind first, then
    // the saved session and the resume plan the next layout pass starts.
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("saved-worker".into(), crate::agents::AgentKind::Codex);
    terminal.set_persisted_agent_session(session);
    terminal.pending_agent_resume_plan = Some(plan);
    terminal.set_detected_state(
        Some(crate::agents::AgentKind::Codex),
        crate::agents::AgentState::Idle,
    );

    assert!(app.start_pending_agent_resumes(true));
    assert!(app.terminal_runtimes.get(&terminal_id).is_some());
    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_restored_codex_pane_resumes_with_startup_update_checks_disabled() {
    let (command, _) = recorded_native_resume("codex", crate::agents::AgentKind::Codex).await;
    assert!(
        command.contains("check_for_update_on_startup=false"),
        "a Bus restart relaunched Codex with its updater enabled: {command:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn a_restored_claude_pane_resumes_with_its_updater_disabled() {
    let (_, env) = recorded_native_resume("claude", crate::agents::AgentKind::Claude).await;
    assert_eq!(env.trim(), "1", "a Bus restart enabled Claude's updater");
}

#[cfg(unix)]
#[tokio::test]
async fn a_restored_cursor_pane_resumes_with_its_updater_disabled() {
    let (command, _) = recorded_native_resume("cursor", crate::agents::AgentKind::Cursor).await;
    assert!(command.contains("--disable-auto-update"), "{command}");
}

#[cfg(unix)]
async fn recorded_native_resume(label: &str, kind: crate::agents::AgentKind) -> (String, String) {
    use std::os::unix::fs::PermissionsExt;
    let _env = test_support::ProcessEnvironment::enter(None, None);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("restored-no-update");
    let pane_id = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    // Execute a recording provider through the real, integrated shell. A raw
    // `head` process cannot acknowledge an editor buffer and must not get input.
    let dir = crate::utils::test_temp::unique_temp_path("bus-resume-recording-shell");
    std::fs::create_dir_all(&dir).unwrap();
    let typed = dir.join("typed");
    let env = dir.join("env");
    let provider = dir.join("record-provider");
    std::fs::write(
        &provider,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$DISABLE_AUTOUPDATER\" > '{}'\nprintf '%s ' \"$@\" > '{}'\nprintf '\\n' >> '{}'\n",
            env.display(),
            typed.display(),
            typed.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&provider, std::fs::Permissions::from_mode(0o755)).unwrap();
    app.state.shell_mode = crate::utils::config::ShellModeConfig::NonLogin;
    let session = crate::agents::resume::catalog::PersistedAgentSession {
        source: format!("herdr:{label}"),
        agent: label.into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("saved-session").unwrap(),
    };
    let mut plan =
        crate::agents::resume::catalog::plan(&session.source, &session.agent, &session.session_ref)
            .unwrap();
    plan.argv[0] = provider.to_string_lossy().into_owned();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("saved-worker".into(), kind);
    terminal.set_persisted_agent_session(session);
    terminal.pending_agent_resume_plan = Some(plan);

    assert!(app.start_pending_agent_resumes(true));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let command = loop {
        if let Ok(text) = std::fs::read_to_string(&typed) {
            if text.ends_with('\n') {
                break text;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "resume command was not typed"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    };
    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
    let env = std::fs::read_to_string(env).unwrap();
    let _ = std::fs::remove_dir_all(dir);
    (command, env)
}

#[test]
fn native_resume_runtime_defaults_preserve_literal_tails_and_owned_capture_extras() {
    for label in ["codex", "cursor", "claude", "pi"] {
        let plan = crate::agents::resume::catalog::AgentResumePlan {
            agent: label.into(),
            argv: vec![label.into(), "--".into(), "literal --no-daemon".into()],
            dedupe_key: "saved".into(),
        };
        let (argv, env) = super::native_resume_launch_inputs_for_test(
            &plan,
            vec!["--capture-marker".into()],
            vec![("CAPTURE_MARKER".into(), "owned".into())],
        );
        assert_eq!(argv[0], label);
        assert_eq!(
            env.iter().find(|(k, _)| k == "CAPTURE_MARKER").unwrap().1,
            "owned"
        );
        assert!(argv.iter().any(|a| a == "--capture-marker"));
        if label != "pi" {
            assert_eq!(&argv[argv.len() - 2..], ["--", "literal --no-daemon"]);
        } else {
            assert_eq!(&argv[..3], plan.argv);
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn suspended_restored_resume_is_not_reported_interactive() {
    let _env = test_support::ProcessEnvironment::enter(None, None);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("suspended-resume");
    let pane = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane).unwrap().clone();
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(app.state.view.terminal_area);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("saved-worker".into(), crate::agents::AgentKind::Claude);
    terminal.pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: "claude".into(),
        argv: vec!["claude".into(), "--resume".into(), "missing".into()],
        dedupe_key: "suspended-resume".into(),
    });
    // The shell for the deferred resume failed to start (or resume extras
    // could not be built): no provider process exists for this conversation.
    assert!(app.suspend_pending_agent_resume(pane, &terminal_id, "shell failed to start"));
    let info = app.collect_agent_infos().pop().unwrap();
    assert!(
        !info.interactive_ready,
        "a suspended resume has no live provider and must not be reported interactive"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn kept_resume_pane_for_deleted_agent_does_not_report_warning() {
    assert_kept_resume_pane_warning(true, &[]);
}

#[cfg(unix)]
#[tokio::test]
async fn kept_resume_pane_for_live_mismatched_agent_still_reports_warning() {
    assert_kept_resume_pane_warning(false, &["bus.resume.suspended"]);
}

#[cfg(unix)]
fn assert_kept_resume_pane_warning(deleted: bool, expected_events: &[&str]) {
    use crate::agents::AgentKind;
    use crate::utils::error_pipe;
    use tracing_subscriber::prelude::*;

    let scratch = crate::utils::test_temp::unique_temp_path("bus-kept-resume-pane");
    let root = scratch.as_path();
    let (agent_name, context) = super::kept_resume_fixture_for_test(root, deleted);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("kept-resume-pane");
    let pane = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane).unwrap().clone();
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent(agent_name.clone(), AgentKind::Claude);
    let facts = super::terminal_resume_facts(terminal);
    let plan =
        super::unstarted_restore_plan(Some(&agent_name), Some(AgentKind::Claude), None).unwrap();
    terminal.pending_agent_resume_plan = Some(plan.clone());

    let mut reporter = error_pipe::Runtime::default();
    reporter.configure(root, Some("reporter"));
    let subscriber =
        tracing_subscriber::registry().with(error_pipe::CaptureLayer::new(root.join("server.log")));
    tracing::subscriber::with_default(subscriber, || {
        let prepared = super::prepare_native_resume(context, &facts, &plan);
        assert!(app.start_prepared_agent_resume(
            super::PendingAgentResumeCandidate {
                pane_id: pane,
                terminal_id: terminal_id.clone(),
                cwd: root.into(),
                plan,
                rows: 30,
                cols: 100,
            },
            prepared,
        ));
    });

    let terminal = &app.state.terminals[&terminal_id];
    assert_eq!(terminal.agent_name.as_deref(), Some(agent_name.as_str()));
    assert!(terminal.pending_agent_resume_plan.is_none());
    assert!(app.terminal_runtimes.get(&terminal_id).is_none());
    let records = error_pipe::drain(root).unwrap();
    let events: Vec<_> = records.iter().map(|record| record.event.as_str()).collect();
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(events, expected_events);
}

#[cfg(unix)]
fn native_attempt_app(
    kind: crate::agents::AgentKind,
    label: &str,
) -> (App, crate::utils::ids::TerminalId) {
    let mut app = test_app();
    let ws = crate::server::workspaces::Workspace::test_new("native-attempt");
    let id = ws.terminal_id(ws.tabs[0].root_pane).unwrap().clone();
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.view.pane_infos = ws.tabs[0].layout.panes(app.state.view.terminal_area);
    app.state.workspaces = vec![ws];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    app.state.default_shell = "/bin/bash".into();
    let t = app.state.terminals.get_mut(&id).unwrap();
    t.restore_managed_agent("bus-r1-a2".into(), kind);
    t.set_persisted_agent_session(crate::agents::resume::catalog::PersistedAgentSession {
        source: format!("herdr:{label}"),
        agent: label.into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("session").unwrap(),
    });
    t.pending_agent_resume_plan = Some(crate::agents::resume::catalog::AgentResumePlan {
        agent: label.into(),
        argv: vec!["/bin/sh".into(), "-c".into(), "read line".into()],
        dedupe_key: "native-attempt".into(),
    });
    (app, id)
}

#[cfg(unix)]
#[tokio::test]
async fn native_resume_failures_keep_owner_and_reason_without_interactive_readiness() {
    for (kind, label) in [
        (crate::agents::AgentKind::Claude, "claude"),
        (crate::agents::AgentKind::Codex, "codex"),
        (crate::agents::AgentKind::Cursor, "cursor"),
    ] {
        for context_failure in [false, true] {
            let root = crate::utils::test_temp::unique_temp_path("native-resume-failure");
            let _env = test_support::ProcessEnvironment::enter(
                context_failure.then_some(root.as_path()),
                context_failure.then_some("bus"),
            );
            let (mut app, id) = native_attempt_app(kind, label);
            app.state.default_shell = root.join("missing-shell").to_string_lossy().into_owned();
            app.start_pending_agent_resumes(true);
            finish_resume_preparation(&mut app).await;
            let info = app.collect_agent_infos().pop().unwrap();
            assert!(
                !info.interactive_ready && !info.launch_pending,
                "{label}, context={context_failure}"
            );
            assert_eq!(info.name.as_deref(), Some("bus-r1-a2"));
            assert_eq!(info.agent_session.as_ref().unwrap().value, "session");
            let json = serde_json::to_value(info).unwrap();
            assert_eq!(json["native_resume"]["name"], "bus-r1-a2");
            assert!(json["native_resume"]["error"]
                .as_str()
                .is_some_and(|e| !e.is_empty()));
            assert!(app.terminal_runtimes.get(&id).is_none());
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_resume_evidence_survives_fast_exit_but_retires_on_confirmation() {
    let _env = test_support::ProcessEnvironment::enter(None, None);
    for confirmed in [false, true] {
        let (mut app, id) = native_attempt_app(crate::agents::AgentKind::Claude, "claude");
        assert!(app.start_pending_agent_resumes(true));
        let before = serde_json::to_value(app.collect_agent_infos().pop().unwrap()).unwrap();
        assert_eq!(before["native_resume"]["session_id"], "session");
        let now = std::time::Instant::now() + std::time::Duration::from_secs(4);
        let t = app.state.terminals.get_mut(&id).unwrap();
        if confirmed {
            t.set_detected_state(
                Some(crate::agents::AgentKind::Claude),
                crate::agents::AgentState::Idle,
            );
            t.reconcile_managed_agent_at(now, false);
        }
        t.set_detected_state_with_screen_signals_at(
            Some(crate::agents::AgentKind::Claude),
            crate::agents::AgentState::Unknown,
            false,
            true,
            None,
            now,
        );
        let infos = app.collect_agent_infos();
        if confirmed {
            assert!(
                infos.is_empty(),
                "a later ordinary exit must not reappear as resume startup"
            );
        } else {
            let after = serde_json::to_value(&infos[0]).unwrap();
            assert_eq!(after["native_resume"]["name"], "bus-r1-a2");
            assert_eq!(after["native_resume"]["session_id"], "session");
            assert!(after["native_resume"]["error"].is_string());
        }
        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn failed_native_resume_keeps_owned_metadata_for_the_next_restart() {
    let _env = test_support::ProcessEnvironment::enter(None, None);
    let (mut app, id) = native_attempt_app(crate::agents::AgentKind::Claude, "claude");
    assert!(app.start_pending_agent_resumes(true));
    app.state
        .terminals
        .get_mut(&id)
        .unwrap()
        .set_detected_state_with_screen_signals_at(
            Some(crate::agents::AgentKind::Claude),
            crate::agents::AgentState::Unknown,
            false,
            true,
            None,
            std::time::Instant::now(),
        );
    let saved = crate::server::persistence::capture(
        &app.state.workspaces,
        &app.state.terminals,
        &app.terminal_runtimes,
        Some(0),
        0,
    );
    let pane = saved.workspaces[0].tabs[0].panes.values().next().unwrap();
    assert_eq!(pane.agent_name.as_deref(), Some("bus-r1-a2"));
    assert_eq!(pane.managed_agent_kind.as_deref(), Some("claude"));
    assert_eq!(pane.agent_session.as_ref().unwrap().value, "session");
    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
}

#[cfg(unix)]
#[tokio::test]
async fn failed_native_resume_never_labels_foreign_work_in_a_snapshot() {
    let _env = test_support::ProcessEnvironment::enter(None, None);
    for (kind, label) in [
        (crate::agents::AgentKind::Cursor, "cursor"),
        (crate::agents::AgentKind::Claude, "claude"),
    ] {
        let (mut app, id) = native_attempt_app(crate::agents::AgentKind::Claude, "claude");
        assert!(app.start_pending_agent_resumes(true));
        let t = app.state.terminals.get_mut(&id).unwrap();
        t.set_detected_state_with_screen_signals_at(
            Some(crate::agents::AgentKind::Claude),
            crate::agents::AgentState::Unknown,
            false,
            true,
            None,
            std::time::Instant::now(),
        );
        t.set_detected_state(Some(kind), crate::agents::AgentState::Idle);
        t.set_persisted_agent_session(crate::agents::resume::catalog::PersistedAgentSession {
            source: format!("herdr:{label}"),
            agent: label.into(),
            session_ref: crate::agents::resume::catalog::AgentSessionRef::id("foreign-session")
                .unwrap(),
        });
        let saved = crate::server::persistence::capture(
            &app.state.workspaces,
            &app.state.terminals,
            &app.terminal_runtimes,
            Some(0),
            0,
        );
        let pane = saved.workspaces[0].tabs[0].panes.values().next().unwrap();
        assert!(pane.agent_name.is_none());
        assert!(pane.managed_agent_kind.is_none());
        assert_eq!(
            pane.agent_session.as_ref().unwrap().value,
            "foreign-session"
        );
        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn native_resume_evidence_is_retired_when_ownership_changes() {
    let _env = test_support::ProcessEnvironment::enter(None, None);
    for foreign_process in [false, true] {
        let (mut app, id) = native_attempt_app(crate::agents::AgentKind::Claude, "claude");
        assert!(app.start_pending_agent_resumes(true));
        let t = app.state.terminals.get_mut(&id).unwrap();
        if foreign_process {
            t.set_detected_state(
                Some(crate::agents::AgentKind::Cursor),
                crate::agents::AgentState::Idle,
            );
        } else {
            t.set_persisted_agent_session(crate::agents::resume::catalog::PersistedAgentSession {
                source: "herdr:claude".into(),
                agent: "claude".into(),
                session_ref: crate::agents::resume::catalog::AgentSessionRef::id("foreign-session")
                    .unwrap(),
            });
        }
        let info = serde_json::to_value(app.collect_agent_infos().pop().unwrap()).unwrap();
        assert!(
            info.get("native_resume").is_none(),
            "old ownership must not reappear after foreign work exits: {info}"
        );
        for (_, runtime) in app.terminal_runtimes.drain() {
            runtime.shutdown();
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_native_grok_resume_does_not_require_bus_capture_environment() {
    use std::os::unix::fs::PermissionsExt;
    let _env = test_support::ProcessEnvironment::enter(None, None);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("native-grok-restore");
    let pane_id = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(Rect::new(0, 0, 100, 30));
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    // This shell consumes the launch text without evaluating it. Even if the
    // restore succeeds, no installed Grok or other model process can run.
    let dir = crate::utils::test_temp::unique_temp_path("bus-native-grok-swallowing-shell");
    std::fs::create_dir_all(&dir).unwrap();
    let shell = dir.join("sh");
    std::fs::write(&shell, "#!/bin/sh\nexec /bin/cat >/dev/null\n").unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o700)).unwrap();
    app.state.default_shell = shell.to_string_lossy().into_owned();
    app.state.shell_mode = crate::utils::config::ShellModeConfig::NonLogin;
    let session = crate::agents::resume::catalog::PersistedAgentSession {
        source: "herdr:grok".into(),
        agent: "grok".into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("native-saved-session")
            .unwrap(),
    };
    let plan =
        crate::agents::resume::catalog::plan(&session.source, &session.agent, &session.session_ref)
            .unwrap();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("saved-grok".into(), crate::agents::AgentKind::Grok);
    terminal.set_persisted_agent_session(session.clone());
    terminal.pending_agent_resume_plan = Some(plan);

    app.start_pending_agent_resumes(true);
    let launched = app.terminal_runtimes.get(&terminal_id).is_some();
    let saved_session = app.state.terminals[&terminal_id]
        .persisted_agent_session
        .clone();
    for (_, runtime) in app.terminal_runtimes.drain() {
        runtime.shutdown();
    }
    let _ = std::fs::remove_dir_all(dir);
    assert!(
        launched,
        "ordinary native Grok resume was suspended because it has no Bus capture PATH"
    );
    assert_eq!(saved_session, Some(session));
}

#[cfg(unix)]
#[test]
fn a_saved_bus_agent_awaiting_its_deferred_resume_keeps_its_identity_in_the_session_snapshot() {
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("pending-resume-snapshot");
    let pane_id = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane_id).cloned().unwrap();
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    let session = crate::agents::resume::catalog::PersistedAgentSession {
        source: "herdr:codex".into(),
        agent: "codex".into(),
        session_ref: crate::agents::resume::catalog::AgentSessionRef::id("saved-session").unwrap(),
    };
    let plan =
        crate::agents::resume::catalog::plan(&session.source, &session.agent, &session.session_ref)
            .unwrap();
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("bus-r1-a2".into(), crate::agents::AgentKind::Codex);
    terminal.set_persisted_agent_session(session);
    // Restored but not started yet (e.g. no client has attached a viewport).
    terminal.pending_agent_resume_plan = Some(plan);

    let snapshot = crate::server::persistence::capture(
        &app.state.workspaces,
        &app.state.terminals,
        &app.terminal_runtimes,
        app.state.active,
        app.state.selected,
    );
    let pane = &snapshot.workspaces[0].tabs[0].panes[&pane_id.raw()];
    assert_eq!(pane.agent_name.as_deref(), Some("bus-r1-a2"));
    assert_eq!(pane.managed_agent_kind.as_deref(), Some("codex"));
}

#[test]
fn deferred_managed_identity_survives_two_restore_capture_roundtrips() {
    use crate::agents::{
        resume::catalog::{AgentSessionRef, PersistedAgentSession},
        AgentKind,
    };
    use std::sync::Arc;
    for (kind, label) in [
        (AgentKind::Claude, "claude"),
        (AgentKind::Codex, "codex"),
        (AgentKind::Cursor, "cursor"),
    ] {
        let mut app = test_app();
        let workspace = crate::server::workspaces::Workspace::test_new("two-restarts");
        let pane = workspace.tabs[0].root_pane;
        let id = workspace.terminal_id(pane).cloned().unwrap();
        app.state.workspaces = vec![workspace];
        app.state.active = Some(0);
        app.state.ensure_test_terminals();
        let terminal = app.state.terminals.get_mut(&id).unwrap();
        terminal.restore_managed_agent("bus-r1-a2".into(), kind);
        terminal.set_persisted_agent_session(PersistedAgentSession {
            source: format!("herdr:{label}"),
            agent: label.into(),
            session_ref: AgentSessionRef::id("saved-session").unwrap(),
        });
        let mut snapshot = crate::server::persistence::capture(
            &app.state.workspaces,
            &app.state.terminals,
            &app.terminal_runtimes,
            app.state.active,
            app.state.selected,
        );
        for _ in 0..2 {
            let (tx, _) = tokio::sync::mpsc::channel(8);
            let restored = crate::server::persistence::restore(
                &snapshot,
                None,
                true,
                tx,
                Arc::new(tokio::sync::Notify::new()),
                Arc::new(crate::utils::render::signal::RenderSignal::default()),
            );
            let terminal = restored.terminals.values().next().unwrap();
            assert!(terminal.pending_agent_resume_plan.is_some(), "{label}");
            assert!(
                !terminal.managed_agent_interactive_ready(),
                "deferred {label} must not receive input"
            );
            assert_eq!(terminal.agent_name.as_deref(), Some("bus-r1-a2"));
            assert_eq!(terminal.managed_agent_kind(), Some(kind));
            snapshot = crate::server::persistence::capture(
                &restored.workspaces,
                &restored.terminals,
                &app.terminal_runtimes,
                Some(0),
                0,
            );
            let pane = snapshot.workspaces[0].tabs[0]
                .panes
                .values()
                .next()
                .unwrap();
            assert_eq!(pane.agent_name.as_deref(), Some("bus-r1-a2"), "{label}");
            assert_eq!(pane.managed_agent_kind.as_deref(), Some(label));
        }
    }
}

#[test]
fn original_provider_resume_preserves_argv_with_grok_environment_present() {
    for (agent, executable) in [
        ("claude", "claude"),
        ("codex", "codex"),
        ("cursor", "cursor-agent"),
    ] {
        let plan = crate::agents::resume::catalog::AgentResumePlan {
            agent: agent.into(),
            argv: vec![executable.into(), "--resume".into(), "saved-session".into()],
            dedupe_key: format!("{agent}-saved"),
        };
        let extras = vec!["--setting".into(), "literal $() argument".into()];
        let argv = resume_argv_for_test(
            &plan,
            vec![
                ("GROK_HOME".into(), "/scratch/irrelevant-home".into()),
                ("PATH".into(), "/scratch/irrelevant-bin:/bin".into()),
            ],
            extras.clone(),
        )
        .unwrap();
        let expected: Vec<String> = plan.argv.iter().cloned().chain(extras).collect();
        assert_eq!(argv, expected, "{agent}");
    }
}

#[tokio::test]
async fn startup_timeout_identity_survives_restart_before_any_provider_session() {
    use crate::agents::{AgentKind, AgentState};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    for (kind, wrapper) in [
        (AgentKind::Claude, None),
        (AgentKind::Claude, Some("claude-argon")),
        (AgentKind::Claude, Some("claude-gpt")),
        (AgentKind::Codex, None),
        (AgentKind::Cursor, None),
        (AgentKind::Grok, None),
        (AgentKind::Kimi, None),
    ] {
        let mut app = test_app();
        let workspace = crate::server::workspaces::Workspace::test_new("timed-out");
        let pane = workspace.tabs[0].root_pane;
        let id = workspace.terminal_id(pane).unwrap().clone();
        app.state.workspaces = vec![workspace];
        app.state.ensure_test_terminals();
        let now = Instant::now();
        let mut writes = None;
        if let Some(wrapper) = wrapper {
            app.state.active = Some(0);
            let pane_id = app.pane_info(0, pane).unwrap().pane_id;
            let (runtime, receiver) = crate::terminal::TerminalRuntime::test_with_channel(80, 24);
            writes = Some(receiver);
            app.terminal_runtimes.insert(id.clone(), runtime);
            app.start_agent(crate::protocol::api::schema::AgentStartParams {
                name: "bus-r1-a2".into(),
                kind: wrapper.into(),
                pane_id,
                args: vec!["--settings".into(), "saved settings.json".into()],
                executable: Some(wrapper.into()),
                grok_home: None,
                kimi_home: None,
                timeout_ms: Some(30_000),
            })
            .unwrap_or_else(|error| panic!("{}", app.agent_start_error_body(error).message));
        } else {
            app.state
                .terminals
                .get_mut(&id)
                .unwrap()
                .begin_managed_agent(
                    "bus-r1-a2".into(),
                    kind,
                    now,
                    Duration::ZERO,
                    Duration::from_secs(30),
                );
        }
        let terminal = app.state.terminals.get_mut(&id).unwrap();
        terminal.set_detected_state(Some(kind), AgentState::Unknown);
        terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
        let snapshot = crate::server::persistence::capture(
            &app.state.workspaces,
            &app.state.terminals,
            &app.terminal_runtimes,
            Some(0),
            0,
        );
        let saved = &snapshot.workspaces[0].tabs[0].panes[&pane.raw()];
        assert_eq!(saved.agent_name.as_deref(), Some("bus-r1-a2"), "{kind:?}");
        assert_eq!(
            saved.managed_agent_kind.as_deref(),
            Some(crate::agents::agent_label(kind))
        );
        assert!(saved.agent_session.is_none());
        let (tx, _) = tokio::sync::mpsc::channel(8);
        let restored = crate::server::persistence::restore(
            &snapshot,
            None,
            true,
            tx,
            Arc::new(tokio::sync::Notify::new()),
            Arc::new(crate::utils::render::signal::RenderSignal::default()),
        );
        let terminal = restored.terminals.values().next().unwrap();
        assert_eq!(terminal.agent_name.as_deref(), Some("bus-r1-a2"));
        assert_eq!(terminal.managed_agent_kind(), Some(kind));
        if let Some(wrapper) = wrapper {
            let plan = terminal.pending_agent_resume_plan.as_ref().unwrap();
            assert_eq!(plan.agent, wrapper);
            assert_eq!(plan.argv, [wrapper]);
            assert_eq!(
                terminal_resume_identity_for_test(terminal).1.as_deref(),
                Some(wrapper)
            );
        }
        drop(writes);
    }
}

#[test]
fn startup_timeout_resume_never_turns_session_selectors_or_input_into_a_fresh_launch() {
    for (kind, executable) in [
        ("claude", "claude"),
        ("cursor", "cursor-agent"),
        ("grok", "grok"),
    ] {
        let restore = |argv: &[String]| {
            crate::server::terminals::unstarted_restore_plan(
                Some("bus-r1-a2"),
                crate::agents::parse_agent_label(kind),
                Some(argv),
            )
        };
        let valid = vec![executable.into(), "--model".into(), "fixture-model".into()];
        assert!(restore(&valid).is_some());
        for tail in [
            vec!["--resume", "00000000-0000-4000-8000-000000000001"],
            vec!["--continue"],
            vec!["--", "a task"],
            vec!["a task"],
        ] {
            let argv = std::iter::once(executable)
                .chain(tail)
                .map(str::to_string)
                .collect::<Vec<_>>();
            assert!(restore(&argv).is_none(), "{kind}: {argv:?}");
        }
    }
}

#[test]
fn startup_timeout_ends_launching_and_restores_grok_short_options() {
    use crate::agents::{AgentKind, AgentState};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("grok-short-resume");
    let pane = workspace.tabs[0].root_pane;
    let id = workspace.terminal_id(pane).unwrap().clone();
    app.state.workspaces = vec![workspace];
    app.state.ensure_test_terminals();
    let terminal = app.state.terminals.get_mut(&id).unwrap();
    let now = Instant::now();
    assert!(crate::agents::providers::grok::launch::validate_args(&[
        "-m".into(),
        "grok-build".into()
    ])
    .is_ok());
    terminal.launch_argv = Some(vec![
        "/usr/bin/env".into(),
        "GROK_HOME=/private/grok-fixture-home".into(),
        "/opt/grok".into(),
        "-m".into(),
        "grok-build".into(),
    ]);
    terminal.begin_managed_agent(
        "bus-r1-a2".into(),
        AgentKind::Grok,
        now,
        Duration::ZERO,
        Duration::from_secs(30),
    );
    terminal.set_detected_state(Some(AgentKind::Grok), AgentState::Unknown);
    terminal.reconcile_managed_agent_at(now + Duration::from_secs(31), false);
    let was_launch_pending = terminal.managed_agent_launch_pending();
    let snapshot = crate::server::persistence::capture(
        &app.state.workspaces,
        &app.state.terminals,
        &app.terminal_runtimes,
        Some(0),
        0,
    );
    assert_eq!(
        snapshot.workspaces[0].tabs[0].panes[&pane.raw()]
            .agent_name
            .as_deref(),
        Some("bus-r1-a2")
    );
    let (tx, _) = tokio::sync::mpsc::channel(8);
    let restored = crate::server::persistence::restore(
        &snapshot,
        None,
        true,
        tx,
        Arc::new(tokio::sync::Notify::new()),
        Arc::new(crate::utils::render::signal::RenderSignal::default()),
    );
    let terminal = restored.terminals.values().next().unwrap();
    assert_eq!(
        terminal.agent_name.as_deref(),
        Some("bus-r1-a2"),
        "valid Grok -m must not restore a nameless shell"
    );
    assert!(terminal.pending_agent_resume_plan.is_some());
    assert!(
        !was_launch_pending,
        "the prior attempt timed out before restart"
    );
}

#[test]
fn magpie_unreachable_gateway_rejects_native_restore_for_both_wrappers() {
    use super::{prepare_native_resume_for_test, AgentResumePlan};
    use crate::agents::providers::launch::gateway_test_support::GatewayOverride;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let _gateway = GatewayOverride::set(url.clone(), None);
    for agent in ["claude-argon", "claude-gpt"] {
        let plan = AgentResumePlan {
            agent: agent.into(),
            argv: vec![agent.into()],
            dedupe_key: agent.into(),
        };
        let error = match prepare_native_resume_for_test(&plan) {
            Ok(_) => panic!("{agent} prepared a native resume with no Magpie listener"),
            Err(error) => error,
        };
        assert!(error.contains("Magpie"), "{error}");
        assert!(error.contains(&url), "{error}");
        assert!(error.contains("magpie serve"), "{error}");
    }
}

#[tokio::test]
async fn magpie_outage_preserves_the_verified_session_for_native_failure_projection() {
    use super::{prepare_native_resume_for_test, AgentResumePlan, PendingAgentResumeCandidate};
    use crate::agents::providers::launch::gateway_test_support::GatewayOverride;
    use crate::agents::resume::catalog::{AgentSessionRef, PersistedAgentSession};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    let _gateway = GatewayOverride::set(url.clone(), None);
    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("magpie-stale-resume");
    let pane = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane).unwrap().clone();
    app.state.view.terminal_area = Rect::new(0, 0, 100, 30);
    app.state.view.pane_infos = workspace.tabs[0].layout.panes(app.state.view.terminal_area);
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();

    let make_session = |value| PersistedAgentSession {
        source: "herdr:claude-argon".into(),
        agent: "claude-argon".into(),
        session_ref: AgentSessionRef::id(value).unwrap(),
    };
    let old = "00000000-0000-4000-8000-000000000001";
    let verified = "00000000-0000-4000-8000-000000000002";
    let plan = AgentResumePlan {
        agent: "claude-argon".into(),
        argv: vec!["claude-argon".into(), "--resume".into(), old.into()],
        dedupe_key: "magpie".into(),
    };
    let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
    terminal.restore_managed_agent("bus-r1-a2".into(), crate::agents::AgentKind::Claude);
    terminal.set_persisted_agent_session(make_session(old));
    let candidate = PendingAgentResumeCandidate {
        pane_id: pane,
        terminal_id,
        cwd: std::env::temp_dir(),
        plan: plan.clone(),
        rows: 30,
        cols: 100,
    };
    let prepared = super::prepare_corrected_resume_for_test(&plan, make_session(verified));
    assert!(app.start_prepared_agent_resume(candidate, prepared));

    let info = app.collect_agent_infos().pop().unwrap();
    let attempt = info.native_resume.unwrap();
    assert_eq!(attempt.session_id.as_deref(), Some(verified));
    let error = attempt.error.as_deref().unwrap();
    assert!(
        error.contains(&url) && error.contains("magpie serve"),
        "{error}"
    );
    assert!(!info.interactive_ready);
    assert!(prepare_native_resume_for_test(&plan).is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn pending_resume_terminal_ignores_retired_session_report_until_launch() {
    use crate::agents::AgentKind;
    use crate::protocol::api::schema::{Method, PaneReportAgentSessionParams, Request};

    const PRIOR_SESSION: &str = "33333333-1234-4567-89ab-333333333333";

    let mut app = test_app();
    let workspace = crate::server::workspaces::Workspace::test_new("agy-reverse");
    let pane = workspace.tabs[0].root_pane;
    let terminal_id = workspace.terminal_id(pane).unwrap().clone();
    app.state.workspaces = vec![workspace];
    app.state.active = Some(0);
    app.state.ensure_test_terminals();
    let plan = super::unstarted_restore_plan(Some("bus-r0-a3"), Some(AgentKind::Antigravity), None)
        .unwrap();
    assert_eq!(plan.argv, ["agy"]);
    {
        let terminal = app.state.terminals.get_mut(&terminal_id).unwrap();
        terminal.restore_managed_agent("bus-r0-a3".into(), AgentKind::Antigravity);
        terminal.pending_agent_resume_plan = Some(plan.clone());
    }

    let facts_before = super::terminal_resume_facts(&app.state.terminals[&terminal_id]);
    assert!(facts_before.session.is_none());

    let pane_id = app.public_pane_id(0, pane).unwrap();
    let report_resp = app.handle_api_request(Request {
        id: "late-session-report".into(),
        method: Method::PaneReportAgentSession(PaneReportAgentSessionParams {
            pane_id,
            source: "herdr:agy".into(),
            agent: "agy".into(),
            seq: Some(1),
            agent_session_id: Some(PRIOR_SESSION.into()),
            agent_session_path: None,
            session_start_source: Some("startup".into()),
            reporter: Vec::new(),
        }),
    });
    assert!(report_resp.contains("\"type\":\"ok\""), "{report_resp}");

    let facts_after = super::terminal_resume_facts(&app.state.terminals[&terminal_id]);
    assert_eq!(facts_after, facts_before);
    assert_eq!(
        app.state.terminals[&terminal_id].pending_agent_resume_plan,
        Some(plan)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn agy_revalidate_rebuilds_once_when_first_uuid_binds_during_prepare() {
    use crate::agents::AgentKind;

    const BOUND_SESSION: &str = "22222222-1234-4567-89ab-222222222222";
    let root = crate::utils::test_temp::unique_temp_path("agy-overlap-rebuild");
    let (agent_name, context) = super::agy_resume_fixture_for_test(&root, "agy-overlap", None);
    let plan = super::unstarted_restore_plan(Some(&agent_name), Some(AgentKind::Antigravity), None)
        .unwrap();
    let facts = super::agy_unstarted_facts_for_test(agent_name.clone());

    // Preparation saw neither a saved UUID nor a pending spool record.
    let prepared = super::prepare_native_resume(context.clone(), &facts, &plan).unwrap();
    assert!(prepared.session.is_none());
    assert!(!prepared.inputs.0.iter().any(|arg| arg == "--conversation"));

    // Coordinator binds the retired SessionStart into state.json before revalidation.
    let _ = super::agy_resume_fixture_for_test(&root, "agy-overlap", Some(BOUND_SESSION));

    // First revalidation requests an off-loop rebuild on the blocking pool for
    // the same launch ID instead of running Git project discovery synchronously.
    let rebuild_launch =
        match super::revalidate_prepared_resume(&context, &facts, &plan, Ok(prepared), None) {
            super::RevalidateOutcome::RebuildAgy { launch_id } => launch_id,
            super::RevalidateOutcome::Ready(_) => {
                panic!("late-bound AGY UUID must schedule an async rebuild")
            }
        };
    assert_eq!(rebuild_launch, "agy-overlap");

    // Second pass runs with the rebuilt result from the blocking pool and succeeds.
    let rebuilt_candidate = super::prepare_native_resume(context.clone(), &facts, &plan);
    let rebuilt = match super::revalidate_prepared_resume(
        &context,
        &facts,
        &plan,
        rebuilt_candidate,
        Some(&rebuild_launch),
    ) {
        super::RevalidateOutcome::Ready(Ok(rebuilt)) => rebuilt,
        super::RevalidateOutcome::Ready(Err(err)) => panic!("rebuilt resume failed: {err}"),
        super::RevalidateOutcome::RebuildAgy { .. } => {
            panic!("AGY rebuild must be bounded to one retry")
        }
    };
    assert_eq!(
        rebuilt
            .session
            .as_ref()
            .map(|s| s.session_ref.value.as_str()),
        Some(BOUND_SESSION)
    );
    assert!(
        rebuilt
            .inputs
            .0
            .windows(2)
            .any(|pair| pair[0] == "--conversation" && pair[1] == BOUND_SESSION),
        "{:?}",
        rebuilt.inputs.0
    );

    // A launch-ID change (different owner/launch) on the rebuilt pass fails closed.
    let _ = super::agy_resume_fixture_for_test(&root, "agy-different-launch", Some(BOUND_SESSION));
    let mismatched_rebuilt = super::prepare_native_resume(context.clone(), &facts, &plan);
    let err = match super::revalidate_prepared_resume(
        &context,
        &facts,
        &plan,
        mismatched_rebuilt,
        Some("agy-overlap"),
    ) {
        super::RevalidateOutcome::Ready(Err(err)) => err,
        _ => panic!("mismatched launch ID must fail closed"),
    };
    assert!(
        err.contains("Bus resume owner changed during preparation"),
        "{err}"
    );

    // A bare (still-sessionless) rebuilt result also fails closed instead of looping.
    let bare_rebuilt = super::prepare_launch_id_only_resume_for_test(&plan, "agy-overlap");
    let err = match super::revalidate_prepared_resume(
        &context,
        &facts,
        &plan,
        bare_rebuilt,
        Some("agy-overlap"),
    ) {
        super::RevalidateOutcome::Ready(Err(err)) => err,
        _ => panic!("sessionless rebuilt pass must fail closed"),
    };
    assert!(
        err.contains("Bus resume owner changed during preparation"),
        "{err}"
    );

    std::fs::remove_dir_all(root).unwrap();
}
