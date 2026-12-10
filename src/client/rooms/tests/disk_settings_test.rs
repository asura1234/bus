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
