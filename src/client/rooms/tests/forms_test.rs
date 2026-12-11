#[test]
fn creation_events_survive_snapshots_from_before_the_created_target() {
    let (mut ui, old_room, _) = fixture();
    let mut created = (*ui.snapshot).clone();
    let room = created.state.create_room("new room").unwrap();
    let mut intermediate = (*ui.snapshot).clone();
    intermediate.revision += 1;
    ui.receive_event(BusEvent::RoomCreated {
        room,
        command_id: 0,
    });
    ui.receive_snapshot(Arc::new(intermediate));
    assert_eq!(ui.room, Some(room), "intermediate snapshot is not deletion");
    assert!(ui
        .pending
        .iter()
        .any(|pending| matches!(pending.command, BusCommand::SelectRoom(id) if id == room)));
    created.revision += 2;
    ui.receive_snapshot(Arc::new(created.clone()));
    assert!(ui.locals.contains_key(&room));
    assert!(ui.locals.contains_key(&old_room));

    let mut added = created.clone();
    let agent = added
        .state
        .create_agent(room, "new agent", Provider::Codex, "/project".into(), None)
        .unwrap();
    created.revision += 1;
    ui.receive_event(BusEvent::AgentAdded {
        agent,
        command_id: 0,
    });
    ui.receive_snapshot(Arc::new(created));
    assert_eq!(ui.terminal, Some(agent));
    assert!(ui
        .pending
        .iter()
        .any(|pending| matches!(pending.command, BusCommand::FocusTerminal(id) if id == agent)));
    added.revision += 2;
    ui.receive_snapshot(Arc::new(added));
    assert_eq!(ui.terminal, Some(agent));
}

fn submit_room_form(ui: &mut BusUi, name: &str) {
    ui.action(render::Action::NewRoom);
    for c in name.chars() {
        key(ui, KeyCode::Char(c), KeyModifiers::NONE);
    }
    key(ui, KeyCode::Enter, KeyModifiers::NONE);
}

fn submit_agent_form(ui: &mut BusUi) {
    ui.action(render::Action::NewAgent);
    let Some(forms::Form::Agent {
        name,
        provider,
        cwd,
        ..
    }) = &mut ui.form
    else {
        panic!("agent form was not opened");
    };
    name.text = "first-agent".into();
    *provider = Some(Provider::ClaudeCode);
    cwd.text = std::env::temp_dir().to_string_lossy().into_owned();
    key(ui, KeyCode::Enter, KeyModifiers::NONE);
}

fn open_edited_file_form(ui: &mut BusUi) {
    ui.action(render::Action::Files);
    let Some(forms::Form::Files(editor)) = &mut ui.form else {
        panic!("file form was not opened");
    };
    editor.text = "newer-input.txt".into();
}

fn assert_edited_file_form_survives(ui: &BusUi, room: RoomId) {
    assert_eq!(ui.room, Some(room));
    assert!(ui.terminal.is_none());
    let Some(forms::Form::Files(editor)) = &ui.form else {
        panic!("newer file form was discarded");
    };
    assert_eq!(editor.text, "newer-input.txt");
}

fn settle_creation_command(ui: &mut BusUi) {
    let ids: Vec<_> = ui.pending.iter().map(|pending| pending.id).collect();
    assert!(ids.iter().any(|id| {
        ui.pending.iter().any(|pending| {
            pending.id == *id
                && matches!(
                    pending.command,
                    BusCommand::CreateRoom(_)
                        | BusCommand::AddAgent(_)
                        | BusCommand::AddOrchestrator(..)
                )
        })
    }));
    for id in &ids {
        if let Some(pending) = ui.pending.iter_mut().find(|pending| pending.id == *id) {
            pending.enqueued = true;
        }
        ui.receive_event(BusEvent::CommandFinished {
            command_id: *id,
            result: Ok(()),
        });
    }
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = *ids.last().expect("commands are pending");
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();
    assert!(!ui.pending.iter().any(|pending| matches!(
        pending.command,
        BusCommand::CreateRoom(_) | BusCommand::AddAgent(_) | BusCommand::AddOrchestrator(..)
    )));
}

#[test]
fn room_created_ack_after_settlement_completes_its_origin_form() {
    let (mut ui, _, _) = fixture();
    submit_room_form(&mut ui, "created-room");
    settle_creation_command(&mut ui);
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    let mut snapshot = (*ui.snapshot).clone();
    let created = snapshot.state.create_room("created-room").unwrap();

    ui.receive_event(BusEvent::RoomCreated {
        room: created,
        command_id,
    });

    assert!(ui.form.is_none());
    assert_eq!(ui.room, Some(created));
}

#[test]
fn room_created_ack_after_dismiss_stays_in_the_selected_room() {
    let (mut ui, first, _) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let selected = snapshot.state.create_room("selected").unwrap();
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    submit_room_form(&mut ui, "created-room");
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    settle_creation_command(&mut ui);
    ui.action(render::Action::Room(selected));
    assert!(ui.form.is_none());
    assert_eq!(ui.room, Some(selected));
    assert_ne!(ui.room, Some(first));

    let mut snapshot = (*ui.snapshot).clone();
    let created = snapshot.state.create_room("created-room").unwrap();
    ui.receive_event(BusEvent::RoomCreated {
        room: created,
        command_id,
    });

    assert_eq!(
        ui.room,
        Some(selected),
        "a stale acknowledgement left the room selected before it arrived"
    );
    assert!(
        !ui.pending.iter().any(|pending| matches!(
            pending.command,
            BusCommand::SelectRoom(id) if id == created
        )),
        "a stale acknowledgement selected the created room"
    );
}

#[test]
fn escape_after_agent_submission_keeps_the_room_open() {
    let (mut ui, room, _) = fixture();
    submit_agent_form(&mut ui);
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    settle_creation_command(&mut ui);
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    assert!(ui.form.is_none());
    assert_eq!(ui.room, Some(room));
    assert!(ui.terminal.is_none());

    let mut snapshot = (*ui.snapshot).clone();
    let added = snapshot
        .state
        .create_agent(
            room,
            "first-agent",
            Provider::ClaudeCode,
            "/projects/first".into(),
            None,
        )
        .unwrap();
    ui.receive_event(BusEvent::AgentAdded {
        agent: added,
        command_id,
    });

    assert_eq!(ui.room, Some(room));
    assert!(
        ui.terminal.is_none(),
        "a stale acknowledgement opened the created terminal after Esc"
    );
    assert!(
        !ui.pending.iter().any(|pending| matches!(
            pending.command,
            BusCommand::FocusTerminal(id) if id == added
        )),
        "a stale acknowledgement focused the created terminal"
    );
}

#[test]
fn agent_submission_closes_before_ack_and_does_not_open_the_terminal() {
    let (mut ui, room, _) = fixture();
    submit_agent_form(&mut ui);
    settle_creation_command(&mut ui);
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    let mut snapshot = (*ui.snapshot).clone();
    let added = snapshot
        .state
        .create_agent(
            room,
            "first-agent",
            Provider::ClaudeCode,
            "/projects/first".into(),
            None,
        )
        .unwrap();

    ui.receive_event(BusEvent::AgentAdded {
        agent: added,
        command_id,
    });

    assert!(ui.form.is_none());
    assert!(ui.terminal.is_none());
}

#[test]
fn room_created_ack_preserves_a_newer_non_dev_form_and_its_room_context() {
    let (mut ui, room, _) = fixture();
    submit_room_form(&mut ui, "created-room");
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    assert!(ui
        .pending
        .iter()
        .any(|pending| matches!(pending.command, BusCommand::CreateRoom(_))));
    ui.action(render::Action::Cancel);
    open_edited_file_form(&mut ui);

    let mut snapshot = (*ui.snapshot).clone();
    let created = snapshot.state.create_room("created-room").unwrap();
    ui.receive_event(BusEvent::RoomCreated {
        room: created,
        command_id,
    });

    assert_edited_file_form_survives(&ui, room);
    assert!(!ui.pending.iter().any(|pending| matches!(
        pending.command,
        BusCommand::SelectRoom(id) if id == created
    )));
}

#[test]
fn room_created_ack_completes_its_still_current_form() {
    let (mut ui, _, _) = fixture();
    submit_room_form(&mut ui, "created-room");
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    let mut snapshot = (*ui.snapshot).clone();
    let created = snapshot.state.create_room("created-room").unwrap();

    ui.receive_event(BusEvent::RoomCreated {
        room: created,
        command_id,
    });

    assert!(ui.form.is_none());
    assert_eq!(ui.room, Some(created));
}

#[test]
fn agent_added_ack_preserves_a_newer_non_dev_form_and_its_room_context() {
    let (mut ui, room, _) = fixture();
    submit_agent_form(&mut ui);
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    assert!(ui
        .pending
        .iter()
        .any(|pending| matches!(pending.command, BusCommand::AddAgent(_))));
    ui.action(render::Action::Cancel);
    open_edited_file_form(&mut ui);

    let mut snapshot = (*ui.snapshot).clone();
    let added = snapshot
        .state
        .create_agent(
            room,
            "first-agent",
            Provider::ClaudeCode,
            "/projects/first".into(),
            None,
        )
        .unwrap();
    ui.receive_event(BusEvent::AgentAdded {
        agent: added,
        command_id,
    });

    assert_edited_file_form_survives(&ui, room);
    assert!(!ui.pending.iter().any(|pending| matches!(
        pending.command,
        BusCommand::FocusTerminal(id) if id == added
    )));
}

#[test]
fn agent_added_ack_does_not_replace_the_room_with_the_terminal() {
    let (mut ui, room, _) = fixture();
    submit_agent_form(&mut ui);
    let command_id = ui.creation_origins.back().expect("creation origin").id;
    let mut snapshot = (*ui.snapshot).clone();
    let added = snapshot
        .state
        .create_agent(
            room,
            "first-agent",
            Provider::ClaudeCode,
            "/projects/first".into(),
            None,
        )
        .unwrap();

    ui.receive_event(BusEvent::AgentAdded {
        agent: added,
        command_id,
    });

    assert!(ui.form.is_none());
    assert!(ui.terminal.is_none());
}

#[test]
fn delayed_hook_consent_preserves_a_newer_form_until_reviewed() {
    let (mut ui, room, _) = fixture();
    submit_agent_form(&mut ui);
    let command_id = ui.creation_origins.back().unwrap().id;
    open_edited_file_form(&mut ui);
    ui.receive_event(BusEvent::SetupRequired {
        command_id,
        input: crate::messaging::coordinator::agents::AddAgent {
            room,
            name: "first-agent".into(),
            provider: Provider::Codex,
            cwd: "/project".into(),
            extra_args: String::new(),
            consent_project_hooks: false,
        },
        orchestrator: None,
        notice: crate::agents::providers::launch::SetupNotice {
            path: "/project/.codex/hooks.json".into(),
            message: "review hooks".into(),
        },
    });
    assert_edited_file_form_survives(&ui, room);

    ui.action(render::Action::Cancel);
    assert!(room_screen(&mut ui, 100, 40).contains("Review hooks"));
    ui.action(render::Action::ReviewAgentSetup(command_id));
    assert!(matches!(ui.form, Some(forms::Form::Consent { .. })));
}

#[test]
fn external_creation_ack_preserves_a_newer_form_and_rename() {
    let (mut ui, room, _) = fixture();
    open_edited_file_form(&mut ui);
    let mut snapshot = (*ui.snapshot).clone();
    let created = snapshot.state.create_room("external-room").unwrap();
    let added = snapshot
        .state
        .create_agent(
            room,
            "external-agent",
            Provider::ClaudeCode,
            "/projects/external".into(),
            None,
        )
        .unwrap();

    ui.receive_event(BusEvent::RoomCreated {
        room: created,
        command_id: 0,
    });
    ui.receive_event(BusEvent::AgentAdded {
        agent: added,
        command_id: 0,
    });

    assert_edited_file_form_survives(&ui, room);

    let (mut ui, room, _) = fixture();
    ui.rename = Some(forms::Rename {
        target: forms::RenameTarget::Room(room),
        editor: editor::Editor::new("newer-room-name".into()),
        error: None,
    });
    ui.receive_event(BusEvent::RoomCreated {
        room: created,
        command_id: 0,
    });
    assert_eq!(ui.room, Some(room));
    assert_eq!(
        ui.rename.as_ref().map(|rename| rename.editor.text.as_str()),
        Some("newer-room-name")
    );
}

#[test]
fn older_room_created_ack_preserves_a_newer_room_form_awaiting_its_own_ack() {
    let (mut ui, room, _) = fixture();
    submit_room_form(&mut ui, "first-created");
    let first_command_id = ui.creation_origins.back().expect("first origin").id;
    settle_creation_command(&mut ui);
    let mut snapshot = (*ui.snapshot).clone();
    let first_created = snapshot.state.create_room("first-created").unwrap();

    // The first command has settled but its RoomCreated acknowledgement is still
    // outstanding (the dev acknowledgement hold produces exactly this order).
    ui.action(render::Action::Cancel);
    submit_room_form(&mut ui, "second-created");
    assert!(matches!(ui.form, Some(forms::Form::Room(_))));
    assert!(ui
        .pending
        .iter()
        .any(|pending| matches!(pending.command, BusCommand::CreateRoom(_))));

    ui.receive_event(BusEvent::RoomCreated {
        room: first_created,
        command_id: first_command_id,
    });

    assert!(
        matches!(ui.form, Some(forms::Form::Room(_))),
        "the first command's acknowledgement closed the newer room form"
    );
    assert_eq!(
        ui.room,
        Some(room),
        "the first command's acknowledgement moved the visible room"
    );
}

#[test]
fn ctrl_chords_open_the_agent_and_file_pickers() {
    let (mut ui, room, _) = fixture();
    ui.locals.get_mut(&room).unwrap().text.insert("keep draft");
    key(&mut ui, KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert!(ui.recipient_menu && ui.form.is_none());
    let (mut ui, room, _) = fixture();
    ui.locals.get_mut(&room).unwrap().text.insert("keep draft");
    key(&mut ui, KeyCode::Char('o'), KeyModifiers::CONTROL);
    assert!(matches!(ui.form, Some(forms::Form::Files(_))));
    assert_eq!(ui.locals[&room].text.text, "keep draft");
}

#[test]
fn settings_space_does_not_toggle_color_blind_mode() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);

    key(&mut ui, KeyCode::Char(' '), KeyModifiers::NONE);

    assert!(!ui.settings.color_blind_mode);
}

#[test]
fn settings_compaction_limit_is_visible_and_editable_with_arrow_keys() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    let screen = room_screen(&mut ui, 120, 40);
    assert!(screen.contains("Max compactions per agent"), "{screen}");
    assert!(screen.contains("‹ 5 ›"), "{screen}");
    for _ in 0..ui.compaction_field() {
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(ui.settings_field, ui.compaction_field());
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(
        serde_json::to_value(&ui.settings).unwrap()["max_compactions_per_agent"],
        6
    );
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetMaxCompactionsPerAgent(6))));
    key(&mut ui, KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(
        serde_json::to_value(&ui.settings).unwrap()["max_compactions_per_agent"],
        5
    );
}

#[test]
fn settings_compaction_limit_mouse_controls_respect_the_allowed_range() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    room_screen(&mut ui, 120, 40);
    assert!(ui
        .view
        .hits
        .iter()
        .any(|hit| hit.action == render::Action::AdjustCompactionLimit(true)));
    ui.settings.max_compactions_per_agent = 100;
    let before = ui.pending.len();
    ui.action(render::Action::AdjustCompactionLimit(true));
    assert_eq!(ui.settings.max_compactions_per_agent, 100);
    assert_eq!(ui.pending.len(), before);
    ui.settings.max_compactions_per_agent = 1;
    ui.action(render::Action::AdjustCompactionLimit(false));
    assert_eq!(ui.settings.max_compactions_per_agent, 1);
    assert_eq!(ui.pending.len(), before);
}

#[test]
fn settings_idle_agents_alert_is_visible_and_editable_with_arrow_keys() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    let screen = room_screen(&mut ui, 120, 40);
    assert!(screen.contains("Idle agents alert (1–10)"), "{screen}");
    assert!(screen.contains("‹ 5 ›"), "{screen}");
    for _ in 0..ui.idle_agents_field() {
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(ui.settings_field, ui.idle_agents_field());
    assert_eq!(ui.idle_agents_field(), ui.compaction_field() + 1);
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(ui.settings.idle_agents_alert, 6);
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetIdleAgentsAlert(6))));
    key(&mut ui, KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(ui.settings.idle_agents_alert, 5);
}

#[test]
fn settings_idle_agents_alert_mouse_controls_respect_the_allowed_range() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    room_screen(&mut ui, 120, 40);
    assert!(ui
        .view
        .hits
        .iter()
        .any(|hit| hit.action == render::Action::AdjustIdleAgentsAlert(true)));
    ui.settings.idle_agents_alert = 10;
    let before = ui.pending.len();
    ui.action(render::Action::AdjustIdleAgentsAlert(true));
    assert_eq!(ui.settings.idle_agents_alert, 10);
    assert_eq!(ui.pending.len(), before);
    ui.settings.idle_agents_alert = 1;
    ui.action(render::Action::AdjustIdleAgentsAlert(false));
    assert_eq!(ui.settings.idle_agents_alert, 1);
    assert_eq!(ui.pending.len(), before);
    ui.action(render::Action::AdjustIdleAgentsAlert(true));
    assert_eq!(ui.settings.idle_agents_alert, 2);
    assert_eq!(ui.pending.len(), before + 1);
}

#[test]
fn settings_idle_alert_minutes_is_visible_and_stops_at_one_and_sixty() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    let screen = room_screen(&mut ui, 120, 40);
    assert!(screen.contains("Idle alert (minutes, 1–60)"), "{screen}");
    for _ in 0..ui.idle_alert_minutes_field() {
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(ui.settings_field, ui.idle_alert_minutes_field());
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(ui.settings.idle_alert_minutes, 6);
    assert!(ui
        .pending
        .iter()
        .any(|pending| { matches!(pending.command, BusCommand::SetIdleAlertMinutes(6)) }));
    ui.settings.idle_alert_minutes = 60;
    let before = ui.pending.len();
    ui.action(render::Action::AdjustIdleAlertMinutes(true));
    assert_eq!(ui.settings.idle_alert_minutes, 60);
    assert_eq!(ui.pending.len(), before);
    ui.settings.idle_alert_minutes = 1;
    ui.action(render::Action::AdjustIdleAlertMinutes(false));
    assert_eq!(ui.settings.idle_alert_minutes, 1);
    assert_eq!(ui.pending.len(), before);
}

#[test]
fn settings_sidebar_width_is_visible_and_editable_with_arrow_keys() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    let screen = room_screen(&mut ui, 120, 40);
    assert!(screen.contains("SIDEBAR"), "{screen}");
    assert!(screen.contains("Sidebar width (20–60)"), "{screen}");
    assert!(screen.contains("‹ 28 ›"), "{screen}");
    for _ in 0..ui.sidebar_width_field() {
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(ui.settings_field, ui.sidebar_width_field());
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(ui.settings.sidebar_width, 29);
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::SetSidebarWidth(29))));
    // The sidebar itself is already wider on the next frame.
    room_screen(&mut ui, 120, 40);
    assert_eq!(ui.view.sidebar.width, 29);
    key(&mut ui, KeyCode::Left, KeyModifiers::NONE);
    assert_eq!(ui.settings.sidebar_width, 28);
    assert!(room_screen(&mut ui, 120, 40).contains("‹ 28 ›"));
}

#[test]
fn quick_stepper_presses_survive_the_echo_of_an_earlier_press() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    room_screen(&mut ui, 120, 40);
    for _ in 0..ui.sidebar_width_field() {
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(ui.settings_field, ui.sidebar_width_field());
    // Three presses before the coordinator answers the first.
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Right, KeyModifiers::NONE);
    assert_eq!(ui.settings.sidebar_width, 31);
    let echo = |width| {
        BusEvent::SettingsChanged(crate::messaging::prefs::settings::BusSettings {
            sidebar_width: width,
            color_blind_mode: true,
            ..Default::default()
        })
    };
    ui.receive_event(echo(29));
    assert_eq!(
        ui.settings.sidebar_width, 31,
        "the first echo must not undo later presses"
    );
    assert!(ui.settings.color_blind_mode, "other fields still arrive");
    assert!(room_screen(&mut ui, 120, 40).contains("‹ 31 ›"));
    // Once every press is answered, the echo is the truth again.
    for pending in ui.pending.iter_mut() {
        pending.result = Some(Ok(()));
    }
    ui.receive_event(echo(31));
    assert_eq!(ui.settings.sidebar_width, 31);
    ui.receive_event(echo(40));
    assert_eq!(ui.settings.sidebar_width, 40);
}

#[test]
fn settings_sidebar_width_mouse_controls_respect_the_allowed_range() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);
    room_screen(&mut ui, 120, 40);
    assert!(ui
        .view
        .hits
        .iter()
        .any(|hit| hit.action == render::Action::AdjustSidebarWidth(true)));
    ui.settings.sidebar_width = 60;
    let before = ui.pending.len();
    ui.action(render::Action::AdjustSidebarWidth(true));
    assert_eq!(ui.settings.sidebar_width, 60);
    assert_eq!(ui.pending.len(), before);
    ui.settings.sidebar_width = 20;
    ui.action(render::Action::AdjustSidebarWidth(false));
    assert_eq!(ui.settings.sidebar_width, 20);
    assert_eq!(ui.pending.len(), before);
    ui.action(render::Action::AdjustSidebarWidth(true));
    assert_eq!(ui.settings.sidebar_width, 21);
    assert_eq!(ui.pending.len(), before + 1);
}

#[test]
fn settings_footer_advertises_enter_as_the_action_key() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Settings);

    let screen = room_screen(&mut ui, 100, 30);

    assert!(screen.contains("Enter changes"), "{screen}");
    assert!(!screen.contains("Space"), "{screen}");
}

#[test]
fn help_enter_is_local_and_preserves_room_context() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    let before = serde_json::to_value(&ui.snapshot.state).unwrap();
    ui.input(
        &RawInputEvent::Paste("/help".into()),
        false,
        &mut Default::default(),
    );
    assert!(ui.form.is_none(), "paste alone must not execute commands");
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(room_screen(&mut ui, 120, 40).contains("Keyboard shortcuts"));
    assert!(ui.locals[&room].text.text.is_empty());
    assert_eq!(ui.locals[&room].recipients, [agent].into());
    assert_eq!(serde_json::to_value(&ui.snapshot.state).unwrap(), before);
    assert!(ui
        .pending
        .iter()
        .all(|p| matches!(p.command, BusCommand::SetDraftText(..))));
    ui.input(
        &RawInputEvent::Paste("do not insert into draft".into()),
        false,
        &mut Default::default(),
    );
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    assert!(ui.form.is_none());
    assert!(ui.locals[&room].text.text.is_empty());
}

#[test]
fn help_scrolls_on_short_terminals_without_sending() {
    let (mut ui, room, _) = fixture();
    ui.locals.get_mut(&room).unwrap().text.insert(" /help ");
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    let start = room_screen(&mut ui, 60, 12);
    assert!(start.contains("Keyboard shortcuts"));
    key(&mut ui, KeyCode::PageDown, KeyModifiers::NONE);
    assert_ne!(room_screen(&mut ui, 60, 12), start);
    key(&mut ui, KeyCode::End, KeyModifiers::NONE);
    assert!(room_screen(&mut ui, 60, 12).contains("Ctrl+Q"));
    key(&mut ui, KeyCode::Home, KeyModifiers::NONE);
    assert_eq!(room_screen(&mut ui, 60, 12), start);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(ui.form.is_none());
}

#[test]
fn help_only_intercepts_the_whole_composer_command() {
    for text in ["/help me with this", "quote: /help", "/helper"] {
        let (mut ui, room, agent) = fixture();
        ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
        ui.locals.get_mut(&room).unwrap().text.insert(text);
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(ui.submissions.len(), 1);
        assert!(ui.form.is_none());
        assert_eq!(ui.locals[&room].text.text, "");
        assert_eq!(ui.submissions[0].draft.text, text);
    }
}

#[test]
fn help_cancels_same_room_unsent_intent_before_it_can_become_an_agent_prompt() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert("original prompt");
    ui.text_changed(room);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(ui.submissions.len(), 1);
    ui.locals.get_mut(&room).unwrap().text = editor::Editor::new("/help".into());
    ui.text_changed(room);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(room_screen(&mut ui, 100, 30).contains("Keyboard shortcuts"));
    let mut snapshot = (*ui.snapshot).clone();
    for pending in &mut ui.pending {
        pending.result = Some(Ok(()));
        snapshot.last_command_id = pending.id;
    }
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();
    assert!(!ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::Submit(..))));
    assert!(ui.locals[&room].text.text.is_empty());
}

#[test]
fn agent_enter_adds_from_non_model_fields_with_its_own_directory_and_escape_cancels() {
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    for field in [0, 3] {
        let (mut ui, room, _) = fixture();
        ui.form = Some(forms::Form::Agent {
            name: editor::Editor::new("frontend".into()),
            provider: Some(Provider::ClaudeCode),
            provider_cursor: Provider::ClaudeCode,
            provider_choices: forms::provider_choices(false),
            cwd: editor::Editor::new(valid_pwd.clone()),
            args: Box::new(editor::Editor::new("--model sonnet".into())),
            field,
            orchestrates: None,
            prompt: None,
        });
        // Only the PWD field owns suggestions; a stale entry elsewhere must not hijack Enter.
        ui.suggestions
            .entries
            .push(crate::agents::providers::suggest::PathSuggestion {
                path: "/projects/backend".into(),
                is_directory: true,
            });
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert!(ui
            .pending
            .iter()
            .any(|p| matches!(&p.command, BusCommand::AddAgent(input)
            if input.room == room && input.name == "frontend" && input.cwd == valid_pwd
            && input.provider == Provider::ClaudeCode && input.extra_args == "--model sonnet")));
        let (mut ui, _, _) = fixture();
        ui.action(render::Action::NewAgent);
        key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
        assert!(ui.form.is_none());
        assert!(!ui
            .pending
            .iter()
            .any(|p| matches!(p.command, BusCommand::AddAgent(_))));
    }
}

#[test]
fn new_agent_starts_without_a_selected_model() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewAgent);

    assert!(room_screen(&mut ui, 100, 30).contains("Choose model"));
}

#[test]
fn add_agent_form_keeps_model_and_pwd_labels_concise() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Provider(Provider::ClaudeCode));

    let screen = room_screen(&mut ui, 100, 30);
    assert!(screen.contains("< Claude Code >"), "{screen}");
    assert!(screen.contains("PWD"), "{screen}");
    assert!(!screen.contains("arrows /"), "{screen}");
    assert!(!screen.contains("(this agent only)"), "{screen}");
}

#[test]
fn model_menu_enter_selects_without_submitting_or_showing_an_error() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Field(1));

    key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

    assert!(matches!(ui.form, Some(forms::Form::Agent { field: 2, .. })));
    assert!(ui
        .pending
        .iter()
        .all(|pending| !matches!(pending.command, BusCommand::AddAgent(_))));
    assert!(ui.error.is_none());
    assert!(room_screen(&mut ui, 100, 30).contains("Claude Code"));
}

#[test]
fn add_agent_rejects_each_missing_required_field_and_keeps_the_form_open() {
    for missing in ["Name", "Model", "PWD"] {
        let (mut ui, _, _) = fixture();
        ui.action(render::Action::NewAgent);
        if let Some(forms::Form::Agent { name, cwd, .. }) = &mut ui.form {
            name.text = "frontend".into();
            if missing == "PWD" {
                cwd.text.clear();
            }
        }
        if missing != "Model" {
            ui.action(render::Action::Provider(Provider::Codex));
        }
        if missing == "Name" {
            if let Some(forms::Form::Agent { name, .. }) = &mut ui.form {
                name.text.clear();
            }
        }

        let capture = crate::utils::logging::test_capture::Capture::default();
        capture.run(|| key(&mut ui, KeyCode::Enter, KeyModifiers::NONE));

        assert!(
            matches!(ui.form, Some(forms::Form::Agent { .. })),
            "{missing}"
        );
        assert!(
            ui.pending
                .iter()
                .all(|pending| !matches!(pending.command, BusCommand::AddAgent(_))),
            "{missing}"
        );
        let error = format!("{missing} is required.");
        let screen = room_screen(&mut ui, 100, 40);
        assert!(screen.contains(&error), "{missing}: {screen}");
        let logs = capture.text();
        assert_eq!(
            logs.matches("bus.form.validation_failed").count(),
            1,
            "{missing}: {logs}"
        );
        assert!(
            logs.contains(&format!("field=\"{}\"", missing.to_lowercase())),
            "{missing}: {logs}"
        );
        assert!(logs.contains(&error), "{missing}: {logs}");
    }
}

#[test]
fn room_creation_needs_only_name_and_does_not_inherit_agent_pwd_error() {
    let (mut ui, _, _) = fixture();
    ui.error = Some("Agent PWD must be an absolute path or ~/ path".into());
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.error = ui.error.clone();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.action(render::Action::NewRoom);
    ui.input(
        &RawInputEvent::Paste("frontend-and-backend".into()),
        false,
        &mut Default::default(),
    );
    assert!(!room_screen(&mut ui, 120, 40).contains("PWD"));
    ui.error = Some("Agent PWD must be an absolute path or ~/ path".into());
    assert!(!room_screen(&mut ui, 120, 40).contains("PWD"));
    ui.error = None;
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.error = Some("Runtime connection unavailable".into());
    ui.receive_snapshot(Arc::new(snapshot));
    assert!(!room_screen(&mut ui, 120, 40).contains("Runtime connection unavailable"));
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(ui.pending.iter().any(
        |p| matches!(&p.command, BusCommand::CreateRoom(name) if name == "frontend-and-backend")
    ));
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewRoom);
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    assert!(ui.form.is_none());
    assert!(!ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::CreateRoom(_))));
}

#[test]
fn add_agent_provider_selection_exposes_all_choices_as_mouse_targets() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Field(1));
    ui.compute_view(100, 30);
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 100, 30));
    ui.render(&mut buffer);
    let text: String = buffer.content.iter().map(|cell| cell.symbol()).collect();
    assert!(
        text.contains("Claude Code") && text.contains("Cursor"),
        "{text}"
    );
}

#[test]
fn path_completion_uses_the_first_result_after_the_query_changes() {
    use crate::agents::providers::suggest::PathSuggestion;
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::Files);
    ui.receive_event(BusEvent::Suggestions {
        query_id: ui.suggestions.query_id,
        result: Ok(["/first", "/second", "/third"]
            .into_iter()
            .map(|path| PathSuggestion {
                path: path.into(),
                is_directory: true,
            })
            .collect()),
    });
    key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(ui.suggestions.selected, 2);
    ui.input(
        &RawInputEvent::Paste("nested".into()),
        false,
        &mut Default::default(),
    );
    ui.receive_event(BusEvent::Suggestions {
        query_id: ui.suggestions.query_id,
        result: Ok(vec![PathSuggestion {
            path: "/nested".into(),
            is_directory: true,
        }]),
    });

    key(&mut ui, KeyCode::Tab, KeyModifiers::NONE);

    assert_eq!(
        ui.form.as_mut().unwrap().editor_mut().unwrap().text,
        "/nested/"
    );
}

#[test]
fn provider_menu_erases_the_pwd_suffix_under_its_choice() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewAgent);
    if let Some(forms::Form::Agent { cwd, .. }) = &mut ui.form {
        *cwd = editor::Editor::new("/projects/underlying-directory-suffix".into());
    }
    ui.action(render::Action::Field(1));
    ui.compute_view(100, 30);
    let choice = ui
        .view
        .hits
        .iter()
        .find(|hit| hit.action == render::Action::Provider(Provider::Cursor))
        .expect("the provider menu offers Cursor")
        .rect;
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 100, 30));
    ui.render(&mut buffer);
    let label: String = (choice.x..choice.right())
        .map(|x| buffer[(x, choice.y)].symbol())
        .collect();

    assert_eq!(
        label.trim(),
        "Cursor",
        "a provider choice must erase the PWD text that its menu covers"
    );
}

fn agent_form_with_open_pwd_suggestions(master: bool) -> BusUi {
    use crate::agents::providers::suggest::PathSuggestion;
    let (mut ui, room, _) = fixture();
    ui.form = Some(forms::Form::Agent {
        name: editor::Editor::new("frontend".into()),
        provider: Some(Provider::ClaudeCode),
        provider_cursor: Provider::ClaudeCode,
        provider_choices: forms::provider_choices(master),
        cwd: editor::Editor::new(std::env::temp_dir().to_string_lossy().into_owned()),
        args: Box::new(editor::Editor::new(String::new())),
        field: 2,
        orchestrates: master.then_some(forms::Orchestrates(Some(room))),
        prompt: master.then(|| {
            Box::new(forms::PromptField {
                editor: editor::Editor::new("You orchestrate.".into()),
                filled: String::new(),
            })
        }),
    });
    ui.receive_event(BusEvent::Suggestions {
        query_id: ui.suggestions.query_id,
        result: Ok([
            "/projects/frontend",
            "/projects/framework",
            "/projects/fresh",
        ]
        .into_iter()
        .map(|path| PathSuggestion {
            path: path.into(),
            is_directory: true,
        })
        .collect()),
    });
    // Hits must exist: the old handler ignores Tab until the list is drawn.
    room_screen(&mut ui, 120, 40);
    ui
}

fn agent_focus(ui: &BusUi) -> (usize, usize, String) {
    let field = match &ui.form {
        Some(forms::Form::Agent { field, .. }) => *field,
        _ => usize::MAX,
    };
    let cwd = match &ui.form {
        Some(forms::Form::Agent { cwd, .. }) => cwd.text.clone(),
        _ => String::new(),
    };
    (field, ui.suggestions.selected, cwd)
}

fn submitted_launch(ui: &BusUi) -> Option<(String, String)> {
    ui.pending
        .iter()
        .find_map(|pending| match &pending.command {
            BusCommand::AddAgent(input) | BusCommand::AddOrchestrator(input, _) => {
                Some((input.cwd.clone(), input.extra_args.clone()))
            }
            _ => None,
        })
}

#[test]
fn tab_moves_agent_form_focus_while_pwd_suggestions_are_open() {
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    for master in [false, true] {
        let mut ui = agent_form_with_open_pwd_suggestions(master);
        key(&mut ui, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(
            agent_focus(&ui),
            (3, 0, valid_pwd.clone()),
            "Tab must focus Additional launch args; master={master}"
        );
        assert_eq!(submitted_launch(&ui), None);
        key(&mut ui, KeyCode::Tab, KeyModifiers::NONE);
        let after_args = if master { 4 } else { 0 };
        assert_eq!(
            agent_focus(&ui).0,
            after_args,
            "the next Tab leaves Additional launch args; master={master}"
        );

        let mut ui = agent_form_with_open_pwd_suggestions(master);
        key(&mut ui, KeyCode::BackTab, KeyModifiers::SHIFT);
        assert_eq!(
            agent_focus(&ui),
            (1, 0, valid_pwd.clone()),
            "Shift+Tab must focus Agent, not the previous suggestion; master={master}"
        );
    }
}

#[test]
fn up_and_down_are_the_only_pwd_list_navigation() {
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    for master in [false, true] {
        let mut ui = agent_form_with_open_pwd_suggestions(master);
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(
            agent_focus(&ui),
            (2, 2, valid_pwd.clone()),
            "Down moves the highlight and stops on the last row; master={master}"
        );
        assert_eq!(submitted_launch(&ui), None);
        key(&mut ui, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(agent_focus(&ui).1, 1);
        key(&mut ui, KeyCode::Up, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Up, KeyModifiers::NONE);
        assert_eq!(
            agent_focus(&ui),
            (2, 0, valid_pwd.clone()),
            "Up moves the highlight and stops on the first row; master={master}"
        );
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(
            agent_focus(&ui),
            (3, 1, valid_pwd.clone()),
            "Tab must not move the directory highlight; master={master}"
        );
    }
}

#[test]
fn enter_submits_the_agent_form_from_each_unambiguous_field() {
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    for master in [false, true] {
        let mut ui = agent_form_with_open_pwd_suggestions(master);
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            submitted_launch(&ui),
            Some((valid_pwd.clone(), String::new())),
            "Enter in PWD must Add the typed directory; master={master}"
        );
        assert!(ui.form.is_none());

        let mut ui = agent_form_with_open_pwd_suggestions(master);
        ui.action(render::Action::Field(0));
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            submitted_launch(&ui).map(|(cwd, _)| cwd),
            Some(valid_pwd.clone()),
            "Enter in Name must Add; master={master}"
        );

        let mut ui = agent_form_with_open_pwd_suggestions(master);
        if let Some(forms::Form::Agent { field, args, .. }) = &mut ui.form {
            *field = 3;
            **args = editor::Editor::new("--verbose".into());
        }
        room_screen(&mut ui, 120, 40);
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            submitted_launch(&ui),
            Some((valid_pwd.clone(), "--verbose".into())),
            "Enter in Additional launch args must Add; master={master}"
        );

        let mut ui = agent_form_with_open_pwd_suggestions(master);
        if let Some(forms::Form::Agent {
            field, provider, ..
        }) = &mut ui.form
        {
            *field = 1;
            *provider = None;
        }
        room_screen(&mut ui, 120, 40);
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            submitted_launch(&ui),
            None,
            "Enter on Agent chooses the model; master={master}"
        );
        assert!(matches!(
            &ui.form,
            Some(forms::Form::Agent {
                provider: Some(Provider::ClaudeCode),
                field: 2,
                ..
            })
        ));

        if master {
            let mut ui = agent_form_with_open_pwd_suggestions(true);
            ui.action(render::Action::Field(forms::PROMPT_FIELD));
            key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
            assert_eq!(submitted_launch(&ui), None);
            assert!(matches!(
                &ui.form,
                Some(forms::Form::Agent { prompt: Some(prompt), .. })
                    if prompt.editor.text.contains('\n')
            ));
        }
    }
}

#[test]
fn ctrl_enter_confirms_the_typed_pwd_even_with_directory_suggestions_open() {
    use crate::agents::providers::suggest::PathSuggestion;
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();

    for expanded in [false, true] {
        let (mut ui, room, _) = fixture();
        ui.form = Some(forms::Form::Agent {
            name: editor::Editor::new("frontend".into()),
            provider: Some(Provider::ClaudeCode),
            provider_cursor: Provider::ClaudeCode,
            provider_choices: forms::provider_choices(false),
            cwd: editor::Editor::new(valid_pwd.clone()),
            args: Box::new(editor::Editor::new(String::new())),
            field: 2,
            orchestrates: None,
            prompt: None,
        });
        if expanded {
            ui.receive_event(BusEvent::Suggestions {
                query_id: ui.suggestions.query_id,
                result: Ok(vec![PathSuggestion {
                    path: "/projects/frontend".into(),
                    is_directory: true,
                }]),
            });
        }

        key(&mut ui, KeyCode::Enter, KeyModifiers::CONTROL);

        let submitted = ui
            .pending
            .iter()
            .find_map(|pending| match &pending.command {
                BusCommand::AddAgent(input) => Some((input.room, input.cwd.as_str())),
                _ => None,
            });
        assert_eq!(
            submitted,
            Some((room, valid_pwd.as_str())),
            "Ctrl+Enter confirms the form's typed directory; suggestions open: {expanded}"
        );
    }
}

#[test]
fn master_pwd_suggestions_stay_visible_and_enter_submits_the_typed_directory() {
    let (mut ui, room, _) = fixture();
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    let mut snapshot = (*ui.snapshot).clone();
    let master = snapshot.state.ensure_master_room();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.action(render::Action::Room(master));
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Provider(Provider::ClaudeCode));
    ui.action(render::Action::Field(2));
    if let Some(forms::Form::Agent { name, cwd, .. }) = &mut ui.form {
        *name = editor::Editor::new("orchestrator".into());
        *cwd = editor::Editor::new(valid_pwd.clone());
    }
    ui.receive_event(BusEvent::Suggestions {
        query_id: ui.suggestions.query_id,
        result: Ok([
            "/projects/frontend",
            "/projects/framework",
            "/projects/fresh",
        ]
        .into_iter()
        .map(|path| crate::agents::providers::suggest::PathSuggestion {
            path: path.into(),
            is_directory: true,
        })
        .collect()),
    });
    for error in [None, Some("PWD must be a directory".to_owned())] {
        ui.error = error;
        let screen = room_screen(&mut ui, 120, 40);
        assert!(screen.contains("System prompt"), "{screen}");
        assert!(screen.contains("Add (Enter)"), "{screen}");
        assert!(screen.contains("/projects/frontend/"), "{screen}");
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        let screen = room_screen(&mut ui, 120, 40);
        let selected = ui.suggestions.selected;
        assert!(
            screen.contains(&format!(
                "{}/",
                ui.suggestions.entries[selected].path.display()
            )),
            "{screen}"
        );
    }
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(ui.form.is_none());
    assert!(ui.pending.iter().any(|p| matches!(
        &p.command,
        BusCommand::AddAgent(input) | BusCommand::AddOrchestrator(input, _)
            if input.cwd == valid_pwd
    )));
    assert_ne!(master, room);
}

#[test]
fn enter_uses_typed_pwd_when_the_suggestion_list_does_not_fit() {
    let (mut ui, _, _) = fixture();
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Provider(Provider::ClaudeCode));
    ui.action(render::Action::Field(2));
    if let Some(forms::Form::Agent { name, cwd, .. }) = &mut ui.form {
        *name = editor::Editor::new("worker".into());
        *cwd = editor::Editor::new(valid_pwd.clone());
    }
    ui.receive_event(BusEvent::Suggestions {
        query_id: ui.suggestions.query_id,
        result: Ok(vec![crate::agents::providers::suggest::PathSuggestion {
            path: "/projects/hidden".into(),
            is_directory: true,
        }]),
    });
    let screen = room_screen(&mut ui, 120, 16);
    assert!(!screen.contains("/projects/hidden"), "{screen}");
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(ui.pending.iter().any(|p| matches!(&p.command,
        BusCommand::AddAgent(input) if input.cwd == valid_pwd)));
}

fn form_rows(ui: &mut BusUi, cols: u16, rows: u16) -> Vec<String> {
    ui.compute_view(cols, rows);
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, cols, rows));
    ui.render(&mut buffer);
    (0..rows)
        .map(|y| (0..cols).map(|x| buffer[(x, y)].symbol()).collect())
        .collect()
}

#[test]
fn provider_menu_stays_below_the_model_field_and_before_pwd() {
    let bin = crate::utils::test_temp::unique_temp_path("bus-claude-wrapper-picker");
    std::fs::create_dir(&bin).unwrap();
    let _path = crate::utils::env::PathOverride::set(&bin);
    let wrappers = [
        (Provider::ClaudeArgon, "claude-argon", "Claude Argon"),
        (Provider::ClaudeGpt, "claude-gpt", "Claude GPT"),
    ];
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Add);
    ui.action(render::Action::Field(1));
    for (provider, executable, label) in wrappers {
        let wrapper = bin.join(executable);
        std::fs::write(&wrapper, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert!(!forms::provider_choices(false).contains(&provider));
            std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        assert!(forms::provider_choices(false).contains(&provider));
        assert!(forms::provider_choices(true).contains(&provider));
        assert!(!form_rows(&mut ui, 100, 30)
            .iter()
            .any(|row| row.contains(label)));
    }
    ui.action(render::Action::Cancel);
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Field(1));
    let short = form_rows(&mut ui, 100, 23);
    for label in ["Claude Argon", "Claude GPT", "Cancel (Esc)", "Add (Enter)"] {
        assert!(short.iter().any(|row| row.contains(label)), "{short:?}");
    }
    let rect_for = |ui: &BusUi, action| {
        ui.view
            .hits
            .iter()
            .find(|hit| hit.action == action)
            .unwrap()
            .rect
    };
    let model = rect_for(&ui, render::Action::Field(1));
    let pwd = rect_for(&ui, render::Action::Field(2));
    for provider in forms::provider_choices(false) {
        let rect = rect_for(&ui, render::Action::Provider(provider));
        assert!(model.bottom() <= rect.y, "{provider:?} covers Model");
        assert!(rect.bottom() <= pwd.y, "{provider:?} covers PWD");
    }
    for (index, (provider, _, _)) in wrappers.into_iter().enumerate() {
        ui.action(render::Action::Field(1));
        if index == 0 {
            for _ in 0..3 {
                key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
            }
        } else {
            key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        }
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(
            ui.form,
            Some(forms::Form::Agent { provider: Some(selected), field: 2, .. }) if selected == provider
        ));
    }

    let mut state = BusState::default();
    let master = state.ensure_master_room();
    state.create_room("work").unwrap();
    let mut ui = BusUi::new(Arc::new(BusSnapshot {
        state,
        revision: 0,
        last_command_id: 0,
        error: None,
    }));
    ui.open_room(master);
    ui.action(render::Action::NewAgent);
    for (provider, executable, label) in wrappers {
        ui.action(render::Action::Field(1));
        let short = form_rows(&mut ui, 100, 23);
        for label in ["Claude Argon", "Claude GPT", "Cancel (Esc)", "Add (Enter)"] {
            assert!(short.iter().any(|row| row.contains(label)), "{short:?}");
        }
        for action in [render::Action::Cancel, render::Action::Add] {
            let rect = rect_for(&ui, action.clone());
            assert!(rect.y < 23);
            assert_eq!(ui.view.hit_at(rect.x, rect.y), Some(&action));
        }
        let rect = rect_for(&ui, render::Action::Provider(provider));
        mouse(
            &mut ui,
            crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left),
            rect.x,
            rect.y,
        );
        assert!(matches!(
            ui.form,
            Some(forms::Form::Agent { provider: Some(selected), field: 2, .. }) if selected == provider
        ));
        std::fs::remove_file(bin.join(executable)).unwrap();
        ui.action(render::Action::Field(1));
        let rows = form_rows(&mut ui, 100, 23);
        let rect = rect_for(&ui, render::Action::Provider(provider));
        assert!(rows[usize::from(rect.y)].contains(label));
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert!(matches!(
            ui.form,
            Some(forms::Form::Agent { provider: Some(selected), .. }) if selected == provider
        ));
    }
    ui.action(render::Action::Cancel);
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Field(1));
    form_rows(&mut ui, 100, 23);
    for (provider, _, _) in wrappers {
        assert!(!ui
            .view
            .hits
            .iter()
            .any(|hit| hit.action == render::Action::Provider(provider)));
    }
    std::fs::remove_dir(bin).unwrap();
}

#[test]
fn agy_appears_in_both_master_orchestrator_and_worker_forms_and_submits_orchestrator() {
    let mut state = BusState::default();
    let master = state.ensure_master_room();
    let room = state.create_room("work").unwrap();
    let mut ui = BusUi::new(Arc::new(BusSnapshot {
        state,
        revision: 0,
        last_command_id: 0,
        error: None,
    }));
    ui.open_room(master);
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Field(1));
    form_rows(&mut ui, 100, 30);
    assert!(
        ui.view
            .hits
            .iter()
            .any(|hit| hit.action == render::Action::Provider(Provider::Agy)),
        "MASTER orchestrator form must offer AGY"
    );
    ui.action(render::Action::Provider(Provider::Agy));
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    if let Some(forms::Form::Agent { name, cwd, .. }) = &mut ui.form {
        *name = editor::Editor::new("agy-orch".into());
        *cwd = editor::Editor::new(valid_pwd);
    }
    key(&mut ui, KeyCode::Enter, KeyModifiers::CONTROL);
    assert!(ui.error.is_none(), "{:?}", ui.error);
    assert!(
        ui.pending.iter().any(|p| matches!(
            &p.command,
            BusCommand::AddOrchestrator(input, spec)
                if input.provider == Provider::Agy && spec.room == room
        )),
        "MASTER form must submit AGY as an orchestrator bound to the work room"
    );

    ui.open_room(room);
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Field(1));
    form_rows(&mut ui, 100, 30);
    assert!(
        ui.view
            .hits
            .iter()
            .any(|hit| hit.action == render::Action::Provider(Provider::Agy)),
        "Work-room worker form must offer AGY"
    );
}

#[test]
fn async_pwd_rejection_reaches_the_room_and_keeps_its_diagnostic_log() {
    let (mut ui, room, _) = fixture();
    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    ui.action(render::Action::NewAgent);
    ui.action(render::Action::Provider(Provider::Codex));
    if let Some(forms::Form::Agent { name, cwd, .. }) = &mut ui.form {
        *name = editor::Editor::new("worker".into());
        *cwd = editor::Editor::new(valid_pwd.clone());
    }
    ui.action(render::Action::Add);
    let id = ui
        .pending
        .iter()
        .find(|pending| matches!(pending.command, BusCommand::AddAgent(_)))
        .unwrap()
        .id;
    let preceding: Vec<_> = ui
        .pending
        .iter()
        .filter(|pending| pending.id < id)
        .map(|pending| pending.id)
        .collect();
    let error = "Agent PWD does not exist";
    let capture = crate::utils::logging::test_capture::Capture::default();
    capture.run(|| {
        for command_id in preceding {
            ui.receive_event(BusEvent::CommandFinished {
                command_id,
                result: Ok(()),
            });
        }
        ui.receive_event(BusEvent::CommandFinished {
            command_id: id,
            result: Err(error.into()),
        });
        let mut snapshot = (*ui.snapshot).clone();
        snapshot.last_command_id = id;
        snapshot.revision += 1;
        ui.receive_snapshot(Arc::new(snapshot));
        ui.settle();
    });
    assert!(ui.error.is_none());
    assert!(ui.form.is_none());
    assert!(room_screen(&mut ui, 100, 40).contains(error));
    let logs = capture.text();
    assert_eq!(logs.matches("bus.command.failed").count(), 1, "{logs}");
    assert_eq!(logs.matches(error).count(), 1, "{logs}");
    assert!(logs.contains(&format!("command_id={id}")), "{logs}");
    assert!(
        logs.contains(&format!("room_id=Some({})", room.0)),
        "{logs}"
    );
    assert!(logs.contains("agent=\"worker\""), "{logs}");
    assert!(logs.contains("field=\"pwd\""), "{logs}");
    assert!(logs.contains(&format!("path={valid_pwd:?}")), "{logs}");
}

#[test]
fn failed_native_launch_stays_bound_to_its_saved_agent() {
    let (mut ui, room, _) = fixture();
    submit_agent_form(&mut ui);
    let command_id = ui.creation_origins.back().unwrap().id;
    let error = "Shell waiting for input after 30 seconds";
    let mut snapshot = (*ui.snapshot).clone();
    let agent = snapshot
        .state
        .create_agent(
            room,
            "first-agent",
            Provider::ClaudeCode,
            "/projects/first".into(),
            None,
        )
        .unwrap();
    snapshot
        .state
        .set_agent_error(agent, Some(error.into()))
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot.clone()));
    ui.settle_agent_creation(command_id, &Err(error.into()));
    assert!(room_screen(&mut ui, 100, 40).contains(error));

    snapshot
        .state
        .rename_agent(agent, "renamed-worker")
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot.clone()));
    assert_eq!(ui.provisional_agents().count(), 0);
    snapshot.state.delete_agent(agent, 0).unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    assert!(!room_screen(&mut ui, 100, 40).contains(error));
}

#[test]
fn suggestion_failure_is_logged_without_a_form_error_dialog() {
    let (mut ui, _, _) = fixture();
    ui.action(render::Action::NewAgent);
    let capture = crate::utils::logging::test_capture::Capture::default();
    capture.run(|| {
        ui.receive_event(BusEvent::Suggestions {
            query_id: ui.suggestions.query_id,
            result: Err("directory unreadable".into()),
        });
    });
    assert!(
        capture.text().contains("directory unreadable"),
        "{}",
        capture.text()
    );
    assert!(!room_screen(&mut ui, 100, 30).contains("OK (Enter)"));
}

#[test]
fn external_room_ack_preserves_the_form_of_a_rejected_creation() {
    let (mut ui, room, _) = fixture();
    submit_room_form(&mut ui, "rejected-room");
    let id = ui
        .pending
        .iter()
        .find(|pending| matches!(pending.command, BusCommand::CreateRoom(_)))
        .expect("room creation is pending")
        .id;
    ui.receive_event(BusEvent::CommandFinished {
        command_id: id,
        result: Err("room already exists".into()),
    });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = id;
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();
    assert!(
        matches!(ui.form, Some(forms::Form::Room(_))),
        "the rejected form must stay open for correction"
    );

    assert!(
        ui.creation_origins.iter().all(|origin| origin.id != id),
        "rejected creation origin was not retired"
    );
    let mut snapshot = (*ui.snapshot).clone();
    let external = snapshot.state.create_room("external-room").unwrap();
    ui.receive_event(BusEvent::RoomCreated {
        room: external,
        command_id: id,
    });
    assert!(
        matches!(ui.form, Some(forms::Form::Room(_))),
        "a replay of the rejected command closed its form"
    );
    ui.receive_event(BusEvent::RoomCreated {
        room: external,
        command_id: 0,
    });

    assert!(
        matches!(ui.form, Some(forms::Form::Room(_))),
        "an external acknowledgement closed the rejected creation's form"
    );
    assert_eq!(
        ui.room,
        Some(room),
        "an external acknowledgement moved the visible room"
    );
}

#[test]
fn add_agent_form_rejects_invalid_pwd_inline_without_creating_provisional_agent() {
    let (mut ui, room, _) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let master = snapshot.state.ensure_master_room();
    ui.receive_snapshot(Arc::new(snapshot));

    let temp_file = std::env::temp_dir().join(format!(
        "bus-invalid-pwd-file-{}-{}.txt",
        std::process::id(),
        crate::utils::time::now_ns()
    ));
    std::fs::write(&temp_file, "not a directory").unwrap();
    let temp_file_str = temp_file.to_string_lossy().into_owned();

    let cases = [
        ("/definitely/missing/bus-inline-pwd", "cannot be read"),
        (
            "relative/path/not-allowed",
            "must be an absolute path or ~/ path",
        ),
        (temp_file_str.as_str(), "must be an existing directory"),
    ];

    for target_room in [room, master] {
        for (bad_pwd, expected_error) in cases {
            ui.open_room(target_room);
            ui.action(render::Action::NewAgent);
            ui.action(render::Action::Provider(Provider::Codex));
            if let Some(forms::Form::Agent { name, cwd, .. }) = &mut ui.form {
                *name = editor::Editor::new("bad-pwd-agent".into());
                *cwd = editor::Editor::new(bad_pwd.into());
            }
            ui.pending.clear();
            let capture = crate::utils::logging::test_capture::Capture::default();
            capture.run(|| ui.action(render::Action::Add));

            assert!(
                matches!(ui.form, Some(forms::Form::Agent { field: 2, ref name, ref cwd, .. }) if name.text == "bad-pwd-agent" && cwd.text == bad_pwd),
                "form must stay open with input preserved and PWD focused for {bad_pwd}"
            );
            assert!(
                !ui.pending.iter().any(|pending| matches!(
                    pending.command,
                    BusCommand::AddAgent(_) | BusCommand::AddOrchestrator(..)
                )),
                "must not submit AddAgent/AddOrchestrator for invalid PWD {bad_pwd}"
            );
            assert_eq!(
                ui.provisional_agents().count(),
                0,
                "must not create a provisional agent for invalid PWD {bad_pwd}"
            );
            let screen = room_screen(&mut ui, 100, 24);
            assert!(
                screen.contains(expected_error),
                "inline error {expected_error:?} must be visible in 24-row form for room {target_room:?}: {screen}"
            );
            let logs = capture.text();
            assert!(logs.contains("bus.form.validation_failed"), "{logs}");
            assert!(logs.contains("field=\"pwd\""), "{logs}");
        }
    }

    let _ = std::fs::remove_file(&temp_file);
}

#[test]
fn add_agent_form_rejects_duplicate_and_reserved_agent_names_inline_without_submitting() {
    let (mut ui, room, _) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let other_room = snapshot.state.create_room("other").unwrap();
    let master = snapshot.state.ensure_master_room();
    snapshot
        .state
        .create_agent(
            other_room,
            "cross-room-worker",
            Provider::Codex,
            "/project".into(),
            None,
        )
        .unwrap();
    let mut saved = serde_json::to_value(&snapshot.state).unwrap();
    saved["bots"] = serde_json::json!({"ci-bot":{"name":"ci-bot","room_id":room}});
    snapshot.state = serde_json::from_value(saved).unwrap();
    ui.receive_snapshot(Arc::new(snapshot));

    let valid_pwd = std::env::temp_dir().to_string_lossy().into_owned();
    let pending_input = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "pending-launch".into(),
        provider: Provider::Codex,
        cwd: valid_pwd.clone(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(pending_input.clone()),
        room,
        pending_input.name.clone(),
    );
    let consent_input = crate::messaging::coordinator::agents::AddAgent {
        name: "pending-consent".into(),
        ..pending_input
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(consent_input.clone()),
        room,
        consent_input.name.clone(),
    );
    let consent_cmd = ui.creation_origins.back().unwrap().id;
    ui.form_generation = ui.form_generation.wrapping_add(1);
    ui.receive_event(BusEvent::SetupRequired {
        command_id: consent_cmd,
        input: consent_input,
        orchestrator: None,
        notice: crate::agents::providers::launch::SetupNotice {
            path: "/project/.codex/hooks.json".into(),
            message: "review hooks".into(),
        },
    });

    let duplicate_cases = [
        ("author", "already used by agent"),
        ("  author  ", "already used by agent"),
        ("cross-room-worker", "already used by agent"),
        ("ci-bot", "already used by bot"),
        ("you", "reserved"),
        ("human", "reserved"),
        ("pending-launch", "already has a pending launch"),
        ("pending-consent", "already has a pending launch"),
    ];

    for target_room in [room, master] {
        for (bad_name, expected_fragment) in duplicate_cases {
            ui.open_room(target_room);
            ui.action(render::Action::NewAgent);
            ui.action(render::Action::Provider(Provider::Codex));
            if let Some(forms::Form::Agent { name, cwd, .. }) = &mut ui.form {
                *name = editor::Editor::new(bad_name.into());
                *cwd = editor::Editor::new(valid_pwd.clone());
            }
            ui.pending.clear();
            let before_creations = ui.agent_creations.len();

            let capture = crate::utils::logging::test_capture::Capture::default();
            capture.run(|| ui.action(render::Action::Add));

            assert!(
                matches!(ui.form, Some(forms::Form::Agent { field: 0, .. })),
                "duplicate name {bad_name:?} must keep form open with Name focused"
            );
            assert!(
                !ui.pending.iter().any(|pending| matches!(
                    pending.command,
                    BusCommand::AddAgent(_) | BusCommand::AddOrchestrator(..)
                )),
                "duplicate name {bad_name:?} must not submit AddAgent/AddOrchestrator"
            );
            assert_eq!(ui.agent_creations.len(), before_creations);
            let screen = room_screen(&mut ui, 100, 30);
            assert!(
                screen.contains(expected_fragment),
                "expected {expected_fragment:?} for {bad_name:?} in room {target_room:?}: {screen}"
            );
            assert!(capture.text().contains("bus.form.validation_failed"));
        }
    }
}

#[test]
fn inline_agent_rename_rejects_duplicate_or_pending_agent_name() {
    let (mut ui, room, agent) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let other_room = snapshot.state.create_room("other").unwrap();
    snapshot
        .state
        .create_agent(
            other_room,
            "taken-elsewhere",
            Provider::Codex,
            "/project".into(),
            None,
        )
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot));

    let pending_input = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "launching-peer".into(),
        provider: Provider::Codex,
        cwd: std::env::temp_dir().to_string_lossy().into_owned(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(pending_input.clone()),
        room,
        pending_input.name,
    );

    for (invalid_name, expected_fragment) in [
        ("taken-elsewhere", "already used by agent"),
        ("launching-peer", "pending launch"),
        ("you", "reserved"),
        ("   ", "Name is required."),
    ] {
        ui.start_rename(forms::RenameTarget::Agent(agent));
        ui.rename.as_mut().unwrap().editor = editor::Editor::new(invalid_name.into());
        ui.pending.clear();
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert!(
            ui.rename.is_some(),
            "invalid agent rename {invalid_name:?} must keep inline rename open"
        );
        assert!(
            !ui.pending
                .iter()
                .any(|pending| matches!(pending.command, BusCommand::RenameAgent(..))),
            "invalid agent rename {invalid_name:?} must not queue RenameAgent"
        );
        let screen = room_screen(&mut ui, 100, 30);
        assert!(
            screen.contains(expected_fragment),
            "rejected rename {invalid_name:?} must display {expected_fragment:?} inline: {screen}"
        );
        // Editing the rename text must clear the stale validation error.
        key(&mut ui, KeyCode::Char('x'), KeyModifiers::NONE);
        assert!(ui.rename.as_ref().unwrap().error.is_none());
        let cleared = room_screen(&mut ui, 100, 30);
        assert!(
            !cleared.contains(expected_fragment),
            "editing after rejection must clear the inline rename error: {cleared}"
        );
    }

    for valid_name in ["author", "unique-worker"] {
        ui.start_rename(forms::RenameTarget::Agent(agent));
        ui.rename.as_mut().unwrap().editor = editor::Editor::new(valid_name.into());
        ui.pending.clear();
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert!(ui.rename.is_none());
        assert!(ui.pending.iter().any(|pending| matches!(
            &pending.command,
            BusCommand::RenameAgent(id, name) if *id == agent && name == valid_name
        )));
    }
}
