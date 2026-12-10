#[test]
fn all_five_agent_and_disk_rows_render_checkboxes_and_toggle_via_mouse_and_enter() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    let screen = room_screen(&mut ui, 120, 60);
    for label in [
        "[x] Max compactions per agent (1–100)",
        "[x] Idle agents alert (1–10)",
        "[x] Idle alert (minutes, 1–60)",
        "[x] Disk warning (GB free)",
        "[x] Disk critical (GB free)",
    ] {
        assert!(screen.contains(label), "missing {label} in:\n{screen}");
    }
    // Sidebar width is not an alert threshold and stays without a checkbox.
    assert!(screen.contains("Sidebar width (20–60)"), "{screen}");
    assert!(!screen.contains("[x] Sidebar width"), "{screen}");

    let toggle_actions = [
        (
            ui.compaction_field(),
            render::Action::ToggleMaxCompactionsPerAgent,
            "[ ] Max compactions per agent (1–100)",
        ),
        (
            ui.idle_agents_field(),
            render::Action::ToggleIdleAgentsAlert,
            "[ ] Idle agents alert (1–10)",
        ),
        (
            ui.idle_alert_minutes_field(),
            render::Action::ToggleIdleAlertMinutes,
            "[ ] Idle alert (minutes, 1–60)",
        ),
        (
            ui.disk_warning_field(),
            render::Action::ToggleDiskWarningGb,
            "[ ] Disk warning (GB free)",
        ),
        (
            ui.disk_critical_field(),
            render::Action::ToggleDiskCriticalGb,
            "[ ] Disk critical (GB free)",
        ),
    ];

    // Mouse click on each checkbox label focuses the row and toggles it off; Space stays inert; Enter toggles back on.
    for (field, action, unchecked_label) in toggle_actions {
        room_screen(&mut ui, 120, 60);
        let rect = ui
            .view
            .hits
            .iter()
            .find(|hit| hit.action == action)
            .unwrap_or_else(|| panic!("missing hit for {action:?}"))
            .rect;
        pointer(
            &mut ui,
            crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            rect.x,
            rect.y,
        );
        assert_eq!(ui.settings_field, field);
        let after_off = room_screen(&mut ui, 120, 60);
        assert!(
            after_off.contains(unchecked_label),
            "expected {unchecked_label} after click in:\n{after_off}"
        );

        // Space is deliberately inert in Settings (matches sound & feishu checkboxes).
        key(&mut ui, KeyCode::Char(' '), KeyModifiers::NONE);
        assert!(
            room_screen(&mut ui, 120, 60).contains(unchecked_label),
            "Space should stay inert for {action:?}"
        );

        // Enter toggles it back on.
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        let after_on = room_screen(&mut ui, 120, 60);
        assert!(
            !after_on.contains(unchecked_label),
            "Enter should toggle {action:?} back on:\n{after_on}"
        );
    }

    assert!(ui.settings.max_compactions_per_agent_enabled);
    assert!(ui.settings.idle_agents_alert_enabled);
    assert!(ui.settings.idle_alert_minutes_enabled);
    assert!(ui.settings.disk_warning_gb_enabled);
    assert!(ui.settings.disk_critical_gb_enabled);
    assert!(ui.pending.iter().any(|p| matches!(
        p.command,
        BusCommand::SetMaxCompactionsPerAgentEnabled(false)
    )));
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetIdleAgentsAlertEnabled(false))));
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetIdleAlertMinutesEnabled(false))));
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetDiskWarningGbEnabled(false))));
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetDiskCriticalGbEnabled(false))));

    // An earlier coordinator SettingsChanged echo must not revert a pending toggle or stepper change.
    ui.action(render::Action::ToggleMaxCompactionsPerAgent);
    ui.action(render::Action::ToggleDiskWarningGb);
    ui.action(render::Action::AdjustCompactionLimit(true));
    ui.receive_event(BusEvent::SettingsChanged(
        crate::messaging::prefs::settings::BusSettings::default(),
    ));
    assert!(!ui.settings.max_compactions_per_agent_enabled);
    assert!(!ui.settings.disk_warning_gb_enabled);
    assert_eq!(ui.settings.max_compactions_per_agent, 6);
}

#[test]
fn failed_alert_checkbox_save_restores_persisted_value_and_keeps_newer_pending_edits() {
    let root = crate::utils::test_temp::unique_temp_path("bus-failed-checkbox-save");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("settings.json");
    crate::messaging::prefs::settings::save(
        &path,
        &crate::messaging::prefs::settings::BusSettings::default(),
    )
    .unwrap();

    let (mut ui, _, _) = fixture();
    ui.settings_path = Some(path.clone());
    ui.action(render::Action::Settings);
    let leave_id = ui.pending.back().unwrap().id;
    ui.action(render::Action::ToggleDiskWarningGb);
    let failed_id = ui.pending.back().unwrap().id;
    // Queue a newer edit to another field so we also verify reconciliation keeps it.
    ui.action(render::Action::ToggleDiskCriticalGb);
    assert!(!ui.settings.disk_warning_gb_enabled);
    assert!(!ui.settings.disk_critical_gb_enabled);

    ui.receive_event(BusEvent::CommandFinished {
        command_id: leave_id,
        result: Ok(()),
    });
    ui.receive_event(BusEvent::CommandFinished {
        command_id: failed_id,
        result: Err("Could not save Bus settings: lock timed out".into()),
    });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = failed_id;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();

    assert!(
        ui.settings.disk_warning_gb_enabled,
        "failed save must restore persisted true for disk warning"
    );
    assert!(
        !ui.settings.disk_critical_gb_enabled,
        "in-flight toggle on disk critical must be preserved"
    );
    let screen = room_screen(&mut ui, 120, 60);
    assert!(screen.contains("[x] Disk warning (GB free)"), "{screen}");
    assert!(screen.contains("[ ] Disk critical (GB free)"), "{screen}");

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn opening_settings_refreshes_alert_checkboxes_from_shared_settings_file() {
    let root = crate::utils::test_temp::unique_temp_path("bus-reopen-settings-refresh");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("settings.json");
    crate::messaging::prefs::settings::save(
        &path,
        &crate::messaging::prefs::settings::BusSettings::default(),
    )
    .unwrap();

    let (mut ui, _, _) = fixture();
    ui.settings_path = Some(path.clone());
    assert!(ui.settings.disk_critical_gb_enabled);

    // Another session or external writer disables disk_critical_gb_enabled.
    crate::messaging::prefs::settings::update(&path, |saved| {
        saved.disk_critical_gb_enabled = false;
    })
    .unwrap();

    // Opening Settings reloads the shared file so the screen shows [ ] and the first click toggles to true.
    ui.action(render::Action::Settings);
    assert!(!ui.settings.disk_critical_gb_enabled);
    let screen = room_screen(&mut ui, 120, 60);
    assert!(screen.contains("[ ] Disk critical (GB free)"), "{screen}");

    ui.action(render::Action::ToggleDiskCriticalGb);
    assert!(ui.settings.disk_critical_gb_enabled);
    assert!(matches!(
        ui.pending.back().map(|p| &p.command),
        Some(BusCommand::SetDiskCriticalGbEnabled(true))
    ));

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn alert_settings_refresh_preserves_session_only_color_blind_mode() {
    let root = crate::utils::test_temp::unique_temp_path("bus-alert-refresh-color-blind");
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("settings.json");
    crate::messaging::prefs::settings::save(
        &path,
        &crate::messaging::prefs::settings::BusSettings::default(),
    )
    .unwrap();

    // Hold the settings lock so saving color_blind_mode fails and stays session-only.
    let _lock = crate::messaging::storage::io::lock(&path.with_extension("json.lock")).unwrap();
    let (mut ui, _, _) = fixture();
    ui.settings_path = Some(path.clone());
    ui.action(render::Action::Settings);
    let leave_id = ui.pending.back().unwrap().id;
    ui.action(render::Action::ToggleColorBlindMode);
    assert!(ui.settings.color_blind_mode);
    assert!(
        !crate::messaging::prefs::settings::load(&path)
            .unwrap()
            .color_blind_mode,
        "disk file remains false while lock is held"
    );

    // Reject a Disk warning toggle: warning must restore to persisted true, while Color blind stays on.
    ui.action(render::Action::ToggleDiskWarningGb);
    let failed_id = ui.pending.back().unwrap().id;
    assert!(!ui.settings.disk_warning_gb_enabled);
    ui.receive_event(BusEvent::CommandFinished {
        command_id: leave_id,
        result: Ok(()),
    });
    ui.receive_event(BusEvent::CommandFinished {
        command_id: failed_id,
        result: Err("Could not save Bus settings: lock timed out".into()),
    });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = failed_id;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();

    assert!(ui.settings.disk_warning_gb_enabled);
    assert!(
        ui.settings.color_blind_mode,
        "failed alert save reconciliation must not turn off session-only Color blind mode"
    );

    // Close and reopen Settings: alert refresh must still keep Color blind mode on.
    ui.action(render::Action::Cancel);
    ui.action(render::Action::Settings);
    assert!(ui.settings.disk_warning_gb_enabled);
    assert!(
        ui.settings.color_blind_mode,
        "reopening Settings must not turn off session-only Color blind mode"
    );
    let screen = room_screen(&mut ui, 120, 60);
    assert!(screen.contains("[x] Color blind mode"), "{screen}");
    assert!(screen.contains("[x] Disk warning (GB free)"), "{screen}");

    drop(_lock);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn disk_settings_arrow_steppers_show_defaults_and_queue_changes() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    let screen = room_screen(&mut ui, 120, 60);
    assert!(screen.contains("Disk warning (GB free)"), "{screen}");
    assert!(screen.contains("Disk critical (GB free)"), "{screen}");
    assert!(screen.contains("‹ 20 ›"), "{screen}");
    assert!(screen.contains("‹ 5 ›"), "{screen}");
    let before = ui.pending.len();
    for _ in 0..ui.disk_warning_field() {
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    }
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(
        serde_json::to_value(&ui.settings).unwrap()["disk_warning_gb"],
        21
    );
    key(&mut ui, KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(
        serde_json::to_value(&ui.settings).unwrap()["disk_warning_gb"],
        20
    );
    key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(
        serde_json::to_value(&ui.settings).unwrap()["disk_critical_gb"],
        6
    );
    key(&mut ui, KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(
        serde_json::to_value(&ui.settings).unwrap()["disk_critical_gb"],
        5
    );
    assert_eq!(ui.pending.len(), before + 4);
}

#[test]
fn disk_settings_mouse_steppers_enforce_both_bounds_and_critical_below_warning() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    room_screen(&mut ui, 120, 60);
    for action in [
        render::Action::AdjustDiskWarningGb(true),
        render::Action::AdjustDiskCriticalGb(false),
    ] {
        assert!(ui.view.hits.iter().any(|hit| hit.action == action));
    }
    for (warning, critical, action) in [
        (10_000, 5, render::Action::AdjustDiskWarningGb(true)),
        (20, 1, render::Action::AdjustDiskCriticalGb(false)),
        (6, 5, render::Action::AdjustDiskWarningGb(false)),
        (6, 5, render::Action::AdjustDiskCriticalGb(true)),
    ] {
        ui.settings.disk_warning_gb = warning;
        ui.settings.disk_critical_gb = critical;
        let before = ui.pending.len();
        ui.action(action);
        assert_eq!(
            (ui.settings.disk_warning_gb, ui.settings.disk_critical_gb),
            (warning, critical)
        );
        assert_eq!(ui.pending.len(), before);
    }
    ui.action(render::Action::AdjustDiskWarningGb(true));
    ui.action(render::Action::AdjustDiskCriticalGb(true));
    assert_eq!(
        (ui.settings.disk_warning_gb, ui.settings.disk_critical_gb),
        (7, 6)
    );
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetDiskWarningGb(7))));
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetDiskCriticalGb(6))));
}
