use super::*;

#[test]
fn pending_delete_keeps_sidebar_details_and_only_the_original_delete_button() {
    let (mut ui, _room, agent) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    snapshot
        .state
        .set_agent_details_disclosed(agent, true)
        .unwrap();
    snapshot.state.prepare_delete_agent(agent).unwrap();
    snapshot
        .state
        .set_agent_error(agent, Some("The terminal could not be closed".into()))
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    let screen = room_screen(&mut ui, 100, 40);
    assert!(screen.contains("main"));
    assert!(screen.contains("/project"));
    assert!(!screen.contains("Retry delete"));
    assert_eq!(
        ui.view
            .hits
            .iter()
            .filter(|hit| {
                hit.action == render::Action::Delete(deletion::DeleteTarget::Agent(agent))
            })
            .count(),
        1
    );
    assert!(ui
        .view
        .hits
        .iter()
        .any(|hit| hit.action == render::Action::Details(agent)));
}

#[test]
fn confirmed_delete_reaches_worker_before_prior_submit_snapshot_arrives() {
    let (mut ui, room, agent) = fixture();
    let (handle, commands) = BusHandle::test_channel(Arc::clone(&ui.snapshot));
    ui.handle = Some(handle);
    let submit = ui.queue(BusCommand::Submit(room, Draft::default()), Effect::Submit);
    ui.tick();
    assert!(matches!(commands.try_recv(), Ok((id, BusCommand::Submit(..))) if id == submit));
    // Worker is polling after Submit; no new snapshot or ack has reached the UI.
    ui.queue(
        BusCommand::SetDraftText(room, "keep draft".into()),
        Effect::None,
    );
    ui.start_delete(deletion::DeleteTarget::Agent(agent));
    ui.confirm_delete();
    let delete = ui.deletion.as_ref().unwrap().command_id.unwrap();
    ui.tick();
    assert!(matches!(
        commands.try_recv(),
        Ok((_, BusCommand::SetDraftText(_, _)))
    ));
    assert!(
        matches!(commands.try_recv(), Ok((id, BusCommand::DeleteAgent(target))) if id == delete && target == agent)
    );
    ui.tick();
    assert!(
        commands.try_recv().is_err(),
        "must not send twice while awaiting ack"
    );
    assert_eq!(
        ui.pending.len(),
        3,
        "exact acknowledgements still retire commands"
    );
    assert!(ui.pending.iter().all(|pending| pending.enqueued));
}

#[test]
fn deletion_snapshot_retires_failed_saves_for_the_deleted_room() {
    let (mut ui, room, _) = fixture();
    let attachment = ui.queue(
        BusCommand::AttachFile(room, "/missing.md".into()),
        Effect::Files(room),
    );
    ui.pending.front_mut().unwrap().enqueued = true;
    ui.start_delete(deletion::DeleteTarget::Room(room));
    ui.confirm_delete();
    let delete = ui.deletion.as_ref().unwrap().command_id.unwrap();
    ui.pending.back_mut().unwrap().enqueued = true;
    ui.receive_event(BusEvent::CommandFinished {
        command_id: attachment,
        result: Err("missing file".into()),
    });
    ui.receive_event(BusEvent::CommandFinished {
        command_id: delete,
        result: Ok(()),
    });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.delete_room(room, 0).unwrap();
    snapshot.last_command_id = delete;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();
    assert!(
        ui.failed.is_empty(),
        "ack must not revive failed saves after deletion"
    );
    ui.request_quit();
    ui.settle();
    assert_eq!(ui.pending.len(), 1);
    assert!(matches!(ui.pending[0].command, BusCommand::Shutdown));
}

#[test]
fn delete_room_warning_blocks_underlying_input_and_escape_preserves_draft() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let (mut ui, room, agent) = fixture();
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert("keep this draft");
    ui.compute_view(100, 30);
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 25, 3);
    let screen = room_screen(&mut ui, 100, 30);
    assert!(screen.contains("Delete room"), "{screen}");
    assert!(screen.contains("1 agent") && screen.contains("session data"));
    assert!(!screen.contains("Project files"));
    assert!(screen.contains("Cancel (Esc)") && screen.contains("OK (Enter)"));
    assert!(
        ui.pending.is_empty(),
        "opening a warning must not delete or navigate"
    );
    key(&mut ui, KeyCode::Char('x'), KeyModifiers::NONE);
    key(&mut ui, KeyCode::F(6), KeyModifiers::NONE);
    ui.input(
        &RawInputEvent::Paste("must not edit".into()),
        false,
        &mut Default::default(),
    );
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 25, 1);
    assert!(room_screen(&mut ui, 100, 30).contains("Delete room"));
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!room_screen(&mut ui, 100, 30).contains("Delete room"));
    assert_eq!(ui.locals[&room].text.text, "keep this draft");
    assert!(ui.snapshot.state.room(room).is_some());
    assert!(ui.snapshot.state.agent(agent).is_some());
    assert!(ui.pending.is_empty());
}

#[test]
fn delete_agent_enter_queues_once_and_escape_returns_to_the_same_terminal() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let (mut ui, _, agent) = fixture();
    ui.open_terminal(agent);
    ui.receive_event(BusEvent::TerminalFocused {
        agent,
        pane_id: "pane".into(),
    });
    ui.pending.clear();
    ui.compute_view(100, 30);
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 25, 8);
    assert!(room_screen(&mut ui, 100, 30).contains("Delete agent"));
    assert!(
        !ui.terminal_ready(Some("pane")),
        "modal must capture terminal input"
    );
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    assert!(ui.terminal_ready(Some("pane")));
    assert!(ui.pending.is_empty());
    ui.compute_view(100, 30);
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 25, 8);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(ui.pending.len(), 1);
    assert!(matches!(ui.pending[0].command, BusCommand::DeleteAgent(id) if id == agent));
    assert!(
        ui.snapshot.state.agent(agent).is_some(),
        "wait for durable success"
    );
    let command_id = ui.pending[0].id;
    ui.receive_event(BusEvent::CommandFinished {
        command_id,
        result: Err("terminal stop failed".into()),
    });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = command_id;
    ui.receive_snapshot(Arc::new(snapshot));
    let capture = crate::utils::logging::test_capture::Capture::default();
    capture.run(|| ui.settle());
    assert!(ui.deletion.is_none());
    let screen = room_screen(&mut ui, 100, 30);
    assert!(!screen.contains("Deletion did not finish"), "{screen}");
    assert!(!screen.contains("OK (Enter)"), "{screen}");
    let logs = capture.text();
    assert!(logs.contains("bus.command.failed"), "{logs}");
    assert!(
        logs.contains(&format!("agent_id=Some({})", agent.0)),
        "{logs}"
    );
    assert!(logs.contains("terminal stop failed"), "{logs}");
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(
        ui.pending.is_empty(),
        "failure acknowledgement must not retry deletion"
    );
    assert!(ui.deletion.is_none());
}

#[test]
fn confirming_room_delete_cancels_unsent_dispatch_but_preserves_other_drafts() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let (mut ui, room, _) = fixture();
    ui.locals.get_mut(&room).unwrap().text.insert("not sent");
    ui.queue(BusCommand::Submit(room, Draft::default()), Effect::Submit);
    ui.compute_view(100, 30);
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 25, 3);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::Submit(..))));
    assert!(ui
        .pending
        .iter()
        .any(|p| matches!(p.command, BusCommand::DeleteRoom(id) if id == room)));
    assert_eq!(
        ui.locals[&room].text.text, "not sent",
        "keep local text until success"
    );
}

#[test]
fn confirmed_room_deletion_reconciles_removed_agents_and_preserves_another_room() {
    use crossterm::event::{MouseButton, MouseEventKind};
    let (mut ui, room, agent) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let keep = snapshot.state.create_room("keep").unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.locals.get_mut(&keep).unwrap().text.insert("other draft");
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert("deleted draft");
    ui.open_terminal(agent);
    ui.pending.clear();
    ui.compute_view(100, 30);
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 25, 3);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    let command_id = ui.pending[0].id;
    ui.pending[0].enqueued = true;
    ui.receive_event(BusEvent::CommandFinished {
        command_id,
        result: Ok(()),
    });
    ui.settle();
    assert!(
        ui.deletion.is_some(),
        "must wait for matching durable snapshot"
    );
    assert!(ui.locals.contains_key(&room));
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.delete_room(room, 0).unwrap();
    snapshot.last_command_id = command_id;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();
    assert!(ui.deletion.is_none());
    assert_eq!(ui.room, Some(keep));
    assert!(ui.terminal.is_none() && ui.target_pane.is_none());
    assert!(!ui.locals.contains_key(&room));
    assert_eq!(ui.locals[&keep].text.text, "other draft");
    assert!(ui
        .pending
        .iter()
        .all(|pending| matches!(pending.command, BusCommand::SelectRoom(id) if id == keep)));
}

#[test]
fn deleting_agent_prunes_checked_recipient_and_last_room_stays_deleted_after_restart() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.delete_agent(agent, 0).unwrap();
    ui.receive_snapshot(Arc::new(snapshot.clone()));
    assert!(ui.locals[&room].recipients.is_empty());
    assert_eq!(ui.room, Some(room));
    snapshot.state.delete_room(room, 0).unwrap();
    ui.receive_snapshot(Arc::new(snapshot.clone()));
    assert!(ui.room.is_none() && ui.locals.is_empty());
    assert!(room_screen(&mut ui, 100, 30)
        .contains("No rooms. Click ROOMS + or press Ctrl+Shift+R to add one."));
    let mut reopened = BusUi::new(Arc::new(snapshot));
    assert!(!reopened.seed_first_room);
    assert!(room_screen(&mut reopened, 100, 30)
        .contains("No rooms. Click ROOMS + or press Ctrl+Shift+R to add one."));
}

#[test]
fn delete_popup_buttons_are_clickable_after_resize_and_repeated_enter_is_ignored() {
    use crossterm::event::{KeyEventKind, MouseButton, MouseEventKind};
    let (mut ui, room, _) = fixture();
    ui.compute_view(100, 30);
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), 25, 3);
    for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
        let mut enter = TerminalKey::new(KeyCode::Enter, KeyModifiers::NONE);
        enter.kind = kind;
        ui.input(&RawInputEvent::Key(enter), false, &mut Default::default());
    }
    assert!(ui.pending.is_empty());
    let screen = room_screen(&mut ui, 60, 12);
    assert!(screen.contains("Cancel (Esc)") && screen.contains("OK (Enter)"));
    let cancel = ui
        .view
        .hits
        .iter()
        .find(|hit| hit.action == render::Action::CancelDelete)
        .unwrap()
        .rect;
    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        cancel.x,
        cancel.y,
    );
    assert!(ui.deletion.is_none() && ui.pending.is_empty());
    ui.compute_view(60, 12);
    let delete = ui
        .view
        .hits
        .iter()
        .find(|hit| hit.action == render::Action::Delete(deletion::DeleteTarget::Room(room)))
        .unwrap()
        .rect;
    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        delete.x,
        delete.y,
    );
    ui.compute_view(60, 12);
    let ok = ui
        .view
        .hits
        .iter()
        .find(|hit| hit.action == render::Action::ConfirmDelete)
        .unwrap()
        .rect;
    mouse(&mut ui, MouseEventKind::Down(MouseButton::Left), ok.x, ok.y);
    assert_eq!(ui.pending.len(), 1);
    assert!(matches!(ui.pending[0].command, BusCommand::DeleteRoom(id) if id == room));
}

#[test]
fn only_the_selected_room_offers_a_delete_button() {
    let (mut ui, first, _) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let second = snapshot.state.create_room("second").unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    for selected in [first, second] {
        ui.open_room(selected);
        ui.compute_view(100, 30);
        let deletable: Vec<_> = ui
            .view
            .hits
            .iter()
            .filter_map(|hit| match hit.action {
                render::Action::Delete(deletion::DeleteTarget::Room(room)) => Some(room),
                _ => None,
            })
            .collect();
        assert_eq!(deletable, [selected]);
    }
}

#[test]
fn delete_warning_ctrl_c_preserves_the_underlying_draft() {
    let (mut ui, room, _) = fixture();
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert("keep this draft");
    ui.start_delete(deletion::DeleteTarget::Room(room));

    key(&mut ui, KeyCode::Char('c'), KeyModifiers::CONTROL);
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);

    assert_eq!(ui.locals[&room].text.text, "keep this draft");
    assert!(ui.pending.is_empty());
    assert!(ui.deletion.is_none());
}

#[test]
fn recipient_menu_enter_does_not_select_all_after_the_highlighted_agent_disappears() {
    let (mut ui, room, _) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    snapshot
        .state
        .create_agent(room, "second", Provider::Codex, "/project".into(), None)
        .unwrap();
    let removed = snapshot
        .state
        .create_agent(room, "third", Provider::Codex, "/project".into(), None)
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    key(&mut ui, KeyCode::Char('p'), KeyModifiers::CONTROL);
    for _ in 0..3 {
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    }
    assert_eq!(ui.recipient_index, Some(3));
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.delete_agent(removed, 0).unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.compute_view(100, 30);
    assert!(ui.recipient_menu);
    assert!(ui.locals[&room].recipients.is_empty());

    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

    assert!(
        ui.locals[&room].recipients.len() <= 1,
        "only the explicitly highlighted All row may select every surviving agent"
    );
}

#[test]
fn clicking_delete_on_failed_provisional_agent_dismisses_row_and_error_banner_immediately() {
    use crossterm::event::{MouseButton, MouseEventKind};

    let (mut ui, room, _) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let master = snapshot.state.ensure_master_room();
    ui.receive_snapshot(Arc::new(snapshot));

    for target_room in [room, master] {
        ui.open_room(target_room);
        let input = crate::messaging::coordinator::agents::AddAgent {
            room: target_room,
            name: "desktopAgentEdit Master".into(),
            provider: Provider::Codex,
            cwd: "~/work/libtv-d".into(),
            extra_args: String::new(),
            consent_project_hooks: false,
        };
        ui.submit_agent_creation(
            BusCommand::AddAgent(input.clone()),
            target_room,
            input.name.clone(),
        );
        let command_id = ui.creation_origins.back().unwrap().id;
        ui.pending.clear();
        let error = "Agent PWD \"~/work/libtv-d\" cannot be read: No such file or directory";
        ui.settle_agent_creation(command_id, &Err(error.into()));

        let screen = room_screen(&mut ui, 120, 40);
        assert!(screen.contains("desktopAgentEdit Master"), "{screen}");
        assert!(
            screen.contains("Could not add desktopAgentEdit Master"),
            "{screen}"
        );

        let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 120, 40));
        ui.render(&mut buffer);
        let delete_col = ui.view.sidebar.width - 3;
        let row = (0..ui.view.sidebar_body.bottom())
            .find(|&y| {
                let line: String = (0..ui.view.sidebar.width - 1)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                line.contains("desktopAgen")
            })
            .expect("failed provisional agent row");
        assert_eq!(buffer[(delete_col, row)].symbol(), "×");

        mouse(
            &mut ui,
            MouseEventKind::Down(MouseButton::Left),
            delete_col,
            row,
        );

        assert!(
            ui.deletion.is_none(),
            "provisional dismissal must not open a confirmation modal"
        );
        assert!(
            ui.pending.is_empty(),
            "must not queue DeleteAgent for client-only row"
        );
        assert_eq!(ui.provisional_agents().count(), 0);
        let after = room_screen(&mut ui, 120, 40);
        assert!(!after.contains("desktopAgen"), "{after}");
        assert!(
            !after.contains("Could not add desktopAgentEdit Master"),
            "{after}"
        );
    }
}

#[test]
fn clicking_delete_on_needs_consent_provisional_agent_dismisses_without_opening_consent_form() {
    use crossterm::event::{MouseButton, MouseEventKind};

    let (mut ui, room, _) = fixture();
    let input = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "hook-worker".into(),
        provider: Provider::Codex,
        cwd: "/project".into(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(input.clone()),
        room,
        input.name.clone(),
    );
    let command_id = ui.creation_origins.back().unwrap().id;
    ui.pending.clear();
    ui.form_generation = ui.form_generation.wrapping_add(1);
    ui.receive_event(BusEvent::SetupRequired {
        command_id,
        input,
        orchestrator: None,
        notice: crate::agents::providers::launch::SetupNotice {
            path: "/project/.codex/hooks.json".into(),
            message: "review hooks".into(),
        },
    });
    assert!(ui.form.is_none());

    ui.compute_view(120, 40);
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 120, 40));
    ui.render(&mut buffer);
    let delete_col = ui.view.sidebar.width - 3;
    let row = (0..ui.view.sidebar_body.bottom())
        .find(|&y| {
            let line: String = (0..ui.view.sidebar.width - 1)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            line.contains("hook-worke")
        })
        .expect("needs-consent provisional agent row");
    assert_eq!(buffer[(delete_col, row)].symbol(), "×");

    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        delete_col,
        row,
    );

    assert!(ui.deletion.is_none());
    assert!(
        ui.form.is_none(),
        "dismissing must not open the stale consent form"
    );
    assert_eq!(ui.provisional_agents().count(), 0);
    assert!(ui.pending.is_empty());
}

#[test]
fn clicking_delete_on_unsent_launching_provisional_agent_drops_pending_command() {
    use crossterm::event::{MouseButton, MouseEventKind};

    let (mut ui, room, _) = fixture();
    let input = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "pending-worker".into(),
        provider: Provider::Codex,
        cwd: "/project".into(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(input.clone()),
        room,
        input.name.clone(),
    );
    let command_id = ui.creation_origins.back().unwrap().id;
    assert!(ui
        .pending
        .iter()
        .any(|pending| pending.id == command_id && !pending.enqueued));

    ui.compute_view(120, 40);
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 120, 40));
    ui.render(&mut buffer);
    let delete_col = ui.view.sidebar.width - 3;
    let row = (0..ui.view.sidebar_body.bottom())
        .find(|&y| {
            let line: String = (0..ui.view.sidebar.width - 1)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            line.contains("pending-worke")
        })
        .expect("launching provisional agent row");
    assert_eq!(buffer[(delete_col, row)].symbol(), "×");

    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        delete_col,
        row,
    );

    assert!(ui.deletion.is_none());
    assert_eq!(ui.provisional_agents().count(), 0);
    assert!(
        !ui.pending.iter().any(|pending| pending.id == command_id),
        "unsent add command must be dropped before dispatch"
    );
    assert!(
        !ui.creation_origins
            .iter()
            .any(|origin| origin.id == command_id),
        "creation origin must be retired"
    );
}

#[test]
fn dismissing_enqueued_launching_agent_auto_deletes_on_late_agent_added_and_preserves_readded_same_name(
) {
    use crossterm::event::{MouseButton, MouseEventKind};

    let (mut ui, room, _) = fixture();
    let input = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "reused-name".into(),
        provider: Provider::Codex,
        cwd: "/project".into(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(input.clone()),
        room,
        input.name.clone(),
    );
    let first_cmd = ui.creation_origins.back().unwrap().id;
    ui.pending
        .iter_mut()
        .find(|pending| pending.id == first_cmd)
        .unwrap()
        .enqueued = true;

    ui.compute_view(120, 40);
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 120, 40));
    ui.render(&mut buffer);
    let delete_col = ui.view.sidebar.width - 3;
    let row = (0..ui.view.sidebar_body.bottom())
        .find(|&y| {
            let line: String = (0..ui.view.sidebar.width - 1)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            line.contains("reused-name")
        })
        .expect("launching provisional row");
    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        delete_col,
        row,
    );
    assert_eq!(ui.provisional_agents().count(), 0);

    assert!(ui.validate_agent_form_name("reused-name").is_ok());
    ui.submit_agent_creation(
        BusCommand::AddAgent(input.clone()),
        room,
        input.name.clone(),
    );
    let second_cmd = ui.creation_origins.back().unwrap().id;
    assert_ne!(first_cmd, second_cmd);

    let mut snapshot = (*ui.snapshot).clone();
    let old_agent = snapshot
        .state
        .create_agent(
            room,
            "reused-name",
            Provider::Codex,
            "/project".into(),
            None,
        )
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot));

    ui.receive_event(BusEvent::AgentAdded {
        agent: old_agent,
        command_id: first_cmd,
    });
    assert!(
        ui.terminal.is_none(),
        "dismissed launch must not open terminal"
    );
    assert_eq!(
        ui.pending
            .iter()
            .filter(
                |pending| matches!(pending.command, BusCommand::DeleteAgent(id) if id == old_agent)
            )
            .count(),
        1,
        "must queue DeleteAgent for the dismissed command's exact AgentId"
    );

    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.delete_agent(old_agent, 0).unwrap();
    let new_agent = snapshot
        .state
        .create_agent(
            room,
            "reused-name",
            Provider::Codex,
            "/project".into(),
            None,
        )
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.receive_event(BusEvent::AgentAdded {
        agent: new_agent,
        command_id: second_cmd,
    });
    assert!(
        !ui.pending.iter().any(
            |pending| matches!(pending.command, BusCommand::DeleteAgent(id) if id == new_agent)
        ),
        "replacement agent with the same name must never be deleted"
    );
}

#[test]
fn dismissing_enqueued_launching_agent_suppresses_late_setup_required_and_pre_roster_failure() {
    use crossterm::event::{MouseButton, MouseEventKind};

    let (mut ui, room, _) = fixture();
    let first = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "late-consent".into(),
        provider: Provider::Codex,
        cwd: "/project".into(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    let second = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "late-fail".into(),
        provider: Provider::Codex,
        cwd: "/missing".into(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(first.clone()),
        room,
        first.name.clone(),
    );
    let first_cmd = ui.creation_origins.back().unwrap().id;
    ui.submit_agent_creation(
        BusCommand::AddAgent(second.clone()),
        room,
        second.name.clone(),
    );
    let second_cmd = ui.creation_origins.back().unwrap().id;
    for pending in &mut ui.pending {
        if pending.id == first_cmd || pending.id == second_cmd {
            pending.enqueued = true;
        }
    }

    for name in ["late-consent", "late-fail"] {
        ui.compute_view(120, 40);
        let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 120, 40));
        ui.render(&mut buffer);
        let delete_col = ui.view.sidebar.width - 3;
        let row = (0..ui.view.sidebar_body.bottom())
            .find(|&y| {
                let line: String = (0..ui.view.sidebar.width - 1)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect();
                line.contains(name)
            })
            .unwrap_or_else(|| panic!("missing {name}"));
        mouse(
            &mut ui,
            MouseEventKind::Down(MouseButton::Left),
            delete_col,
            row,
        );
    }
    assert_eq!(ui.provisional_agents().count(), 0);

    ui.receive_event(BusEvent::SetupRequired {
        command_id: first_cmd,
        input: first,
        orchestrator: None,
        notice: crate::agents::providers::launch::SetupNotice {
            path: "/project/.codex/hooks.json".into(),
            message: "review hooks".into(),
        },
    });
    assert!(
        ui.form.is_none(),
        "late SetupRequired must not open consent form"
    );
    assert_eq!(ui.provisional_agents().count(), 0);

    ui.receive_event(BusEvent::CommandFinished {
        command_id: second_cmd,
        result: Err("Agent PWD does not exist".into()),
    });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = second_cmd;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();

    let screen = room_screen(&mut ui, 120, 40);
    assert_eq!(ui.provisional_agents().count(), 0);
    assert!(!screen.contains("late-fail"), "{screen}");
    assert!(!screen.contains("Could not add late-fail"), "{screen}");
    assert!(!ui
        .pending
        .iter()
        .any(|pending| matches!(pending.command, BusCommand::DeleteAgent(_))));
}

#[test]
fn dismissing_enqueued_launching_agent_auto_deletes_on_late_post_roster_launch_failure() {
    use crossterm::event::{MouseButton, MouseEventKind};

    let (mut ui, room, _) = fixture();
    let input = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "post-roster-fail".into(),
        provider: Provider::Codex,
        cwd: "/project".into(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(input.clone()),
        room,
        input.name.clone(),
    );
    let first_cmd = ui.creation_origins.back().unwrap().id;
    ui.pending
        .iter_mut()
        .find(|pending| pending.id == first_cmd)
        .unwrap()
        .enqueued = true;

    ui.compute_view(120, 40);
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 120, 40));
    ui.render(&mut buffer);
    let delete_col = ui.view.sidebar.width - 3;
    let row = (0..ui.view.sidebar_body.bottom())
        .find(|&y| {
            let line: String = (0..ui.view.sidebar.width - 1)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            line.contains("post-roster")
        })
        .expect("launching provisional row");
    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        delete_col,
        row,
    );

    ui.submit_agent_creation(
        BusCommand::AddAgent(input.clone()),
        room,
        input.name.clone(),
    );
    let second_cmd = ui.creation_origins.back().unwrap().id;

    let mut snapshot = (*ui.snapshot).clone();
    let failed_agent = snapshot
        .state
        .create_agent(
            room,
            "post-roster-fail",
            Provider::Codex,
            "/project".into(),
            None,
        )
        .unwrap();
    let attempt = snapshot.state.begin_launch_attempt(
        "post-roster-fail",
        Provider::Codex,
        room,
        LaunchKind::Create,
        1,
    );
    snapshot
        .state
        .attach_launch_attempt(attempt, failed_agent)
        .unwrap();
    assert!(snapshot.state.settle_launch_attempt(
        attempt,
        &AgentRuntimeIdentity::default(),
        LaunchOutcome::Failed,
        Some("terminal_rejected"),
        2,
    ));
    snapshot
        .state
        .set_agent_error(failed_agent, Some("terminal rejected".into()))
        .unwrap();
    snapshot.last_command_id = first_cmd;

    ui.receive_event(BusEvent::AgentLaunchFailed {
        agent: failed_agent,
        command_id: first_cmd,
    });
    ui.receive_event(BusEvent::CommandFinished {
        command_id: first_cmd,
        result: Err("terminal rejected".into()),
    });
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();

    assert_eq!(
        ui.pending
            .iter()
            .filter(|pending| matches!(pending.command, BusCommand::DeleteAgent(id) if id == failed_agent))
            .count(),
        1,
        "post-roster failure of a dismissed launch must queue DeleteAgent for that exact AgentId"
    );
    let screen = room_screen(&mut ui, 120, 40);
    assert!(
        !screen.contains("Could not add post-roster-fail"),
        "dismissed launch must not surface a stale creation error banner: {screen}"
    );

    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.delete_agent(failed_agent, 0).unwrap();
    let new_agent = snapshot
        .state
        .create_agent(
            room,
            "post-roster-fail",
            Provider::Codex,
            "/project".into(),
            None,
        )
        .unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.receive_event(BusEvent::AgentAdded {
        agent: new_agent,
        command_id: second_cmd,
    });
    assert!(!ui
        .pending
        .iter()
        .any(|pending| matches!(pending.command, BusCommand::DeleteAgent(id) if id == new_agent)));
}

#[test]
fn dismissing_provisional_agent_clears_matching_open_consent_form_and_preserves_unrelated_form() {
    let (mut ui, room, _) = fixture();
    let input = crate::messaging::coordinator::agents::AddAgent {
        room,
        name: "consent-owner".into(),
        provider: Provider::Codex,
        cwd: "/project".into(),
        extra_args: String::new(),
        consent_project_hooks: false,
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(input.clone()),
        room,
        input.name.clone(),
    );
    let first_cmd = ui.creation_origins.back().unwrap().id;
    ui.receive_event(BusEvent::SetupRequired {
        command_id: first_cmd,
        input: input.clone(),
        orchestrator: None,
        notice: crate::agents::providers::launch::SetupNotice {
            path: "/project/.codex/hooks.json".into(),
            message: "review hooks".into(),
        },
    });
    assert!(matches!(
        ui.form,
        Some(forms::Form::Consent { command_id, .. }) if command_id == first_cmd
    ));

    let other = crate::messaging::coordinator::agents::AddAgent {
        name: "other-provisional".into(),
        ..input
    };
    ui.submit_agent_creation(
        BusCommand::AddAgent(other.clone()),
        room,
        other.name.clone(),
    );
    let other_cmd = ui.creation_origins.back().unwrap().id;
    ui.open_form(forms::Form::Consent {
        command_id: first_cmd,
        input: crate::messaging::coordinator::agents::AddAgent {
            room,
            name: "consent-owner".into(),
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

    ui.dismiss_provisional_agent(other_cmd);
    assert!(
        matches!(ui.form, Some(forms::Form::Consent { command_id, .. }) if command_id == first_cmd),
        "dismissing an unrelated provisional agent must preserve the open consent form"
    );

    ui.dismiss_provisional_agent(first_cmd);
    assert!(
        ui.form.is_none(),
        "dismissing the creation owning the open consent form must clear it"
    );
}
