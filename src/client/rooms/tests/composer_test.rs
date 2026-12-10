#[test]
fn multi_paragraph_bracketed_paste_with_host_color_replies_round_trips_into_draft() {
    let expected = "First paragraph.\n\n第二段 🚌\n\nThird @author + paragraph.\n\nFourth paragraph.\n\nFifth paragraph.\n";
    for terminator in ["\x1b\\", "\x07"] {
        let mut payload = format!("\x1b]10;rgb:eeee/dddd/cccc{terminator}");
        for (index, ch) in expected.chars().enumerate() {
            payload.push(ch);
            if index == 20 {
                for palette_index in 0..=255 {
                    payload.push_str(&format!(
                        "\x1b]4;{palette_index};rgb:1111/2222/3333{terminator}"
                    ));
                }
            }
        }
        payload.push_str(&format!("\x1b]11;rgb:0000/1111/2222{terminator}"));
        payload.push_str("\x1b[201~");

        for chunk_size in [1, 7, payload.len()] {
            let (mut ui, room, _) = fixture();
            let mut framer = crate::protocol::keys::host::RawInputByteFramer::for_host_input();
            framer.host_color_query_sent();
            assert!(framer.push(b"\x1b[200~").is_empty());
            let mut chunks = Vec::new();
            for chunk in payload.as_bytes().chunks(chunk_size) {
                chunks.extend(framer.push(chunk));
            }
            chunks.extend(framer.flush_timeout());
            let mut replies = 0;
            let mut pastes = 0;
            for chunk in chunks {
                for event in crate::protocol::keys::host::parse_raw_input_bytes_sync(&chunk) {
                    match &event {
                        RawInputEvent::HostDefaultColor { .. }
                        | RawInputEvent::HostPaletteColors { .. } => replies += 1,
                        RawInputEvent::Paste(_) => pastes += 1,
                        other => panic!("unexpected paste input: {other:?}"),
                    }
                    ui.input(&event, false, &mut Default::default());
                }
            }
            assert_eq!(
                ui.locals[&room].text.text, expected,
                "chunk size {chunk_size}"
            );
            assert_eq!(replies, 258, "host replies must retain their routing");
            assert_eq!(pastes, 1, "one paste must remain one edit");
            assert!(ui.pending.iter().all(|pending| !matches!(
                pending.command,
                BusCommand::Submit(..) | BusCommand::AttachFile(..)
            )));
        }
    }
}

#[test]
fn multi_paragraph_bracketed_paste_preserves_terminal_line_endings_in_draft() {
    let expected = "\nFirst paragraph.\n\n第二段 🚌\n\nThird paragraph.\n\nFourth paragraph.\n\nFifth paragraph.\n";
    for line_ending in ["\n", "\r", "\r\n"] {
        let (mut ui, room, _) = fixture();
        let raw = format!("\x1b[200~{}\x1b[201~", expected.replace('\n', line_ending));
        for event in crate::protocol::keys::host::parse_raw_input_bytes_sync(raw.as_bytes()) {
            ui.input(&event, false, &mut Default::default());
        }
        assert_eq!(ui.locals[&room].text.text, expected, "{line_ending:?}");
    }
}

#[test]
fn typing_plus_in_the_composer_inserts_plus() {
    for input in shifted_symbol_encodings('+', '=') {
        let (mut ui, room, _) = fixture();
        ui.input(
            &RawInputEvent::Key(input.clone()),
            false,
            &mut Default::default(),
        );
        assert_eq!(ui.locals[&room].text.text, "+", "for {input:?}");
        assert!(ui.form.is_none() && !ui.recipient_menu, "for {input:?}");
    }
}

#[test]
fn every_shifted_symbol_types_into_the_composer() {
    let shifted = [
        ('~', '`'),
        ('!', '1'),
        ('@', '2'),
        ('#', '3'),
        ('$', '4'),
        ('%', '5'),
        ('^', '6'),
        ('&', '7'),
        ('*', '8'),
        ('(', '9'),
        (')', '0'),
        ('_', '-'),
        ('+', '='),
        ('{', '['),
        ('}', ']'),
        ('|', '\\'),
        (':', ';'),
        ('"', '\''),
        ('<', ','),
        ('>', '.'),
        ('?', '/'),
    ];
    for (symbol, base) in shifted {
        for input in shifted_symbol_encodings(symbol, base) {
            let (mut ui, room, agent) = fixture();
            ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
            ui.input(
                &RawInputEvent::Key(input.clone()),
                false,
                &mut Default::default(),
            );
            assert_eq!(
                ui.locals[&room].text.text,
                symbol.to_string(),
                "{symbol} was not typed for {input:?}"
            );
            assert!(ui.form.is_none() && !ui.recipient_menu);
        }
    }
}

#[test]
fn symbols_stay_literal_in_paste_and_forms() {
    let (mut ui, room, _) = fixture();
    for event in [
        RawInputEvent::Paste("@author + file.md".into()),
        RawInputEvent::Text(crate::protocol::keys::TextCommit::new("@+")),
    ] {
        ui.input(&event, false, &mut Default::default());
    }
    assert_eq!(ui.locals[&room].text.text, "@author + file.md@+");
    assert!(!ui.recipient_menu && ui.form.is_none());
    key(&mut ui, KeyCode::Char('o'), KeyModifiers::CONTROL);
    for symbol in ['@', '+'] {
        key(&mut ui, KeyCode::Char(symbol), KeyModifiers::SHIFT);
    }
    let Some(forms::Form::Files(editor)) = &ui.form else {
        panic!("file form lost")
    };
    assert_eq!(editor.text, "~/@+");
}

#[test]
fn enter_without_checked_agents_opens_the_picker_and_preserves_draft() {
    let (mut ui, room, _) = fixture();
    for text in ["hello", "@author hello", "/help me", "/other"] {
        ui.locals.get_mut(&room).unwrap().text = editor::Editor::new(text.into());
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert!(ui
            .pending
            .iter()
            .all(|p| !matches!(p.command, BusCommand::Submit(..))));
        assert_eq!(ui.locals[&room].text.text, text);
        assert!(ui.recipient_menu);
        assert!(!room_screen(&mut ui, 100, 30).contains("Choose agents with @ before sending."));
        key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    }
    ui.locals.get_mut(&room).unwrap().text = editor::Editor::default();
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!ui.recipient_menu);
    ui.locals.get_mut(&room).unwrap().text = editor::Editor::new("/help".into());
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert!(room_screen(&mut ui, 100, 30).contains("Keyboard shortcuts"));
}

#[test]
fn explicit_recipient_selection_is_required_after_repeated_submit_keys() {
    for modifiers in [KeyModifiers::NONE, KeyModifiers::ALT] {
        let (mut ui, room, agent) = fixture();
        ui.locals.get_mut(&room).unwrap().text.insert("keep this draft");

        key(&mut ui, KeyCode::Enter, modifiers);
        assert!(ui.recipient_menu);
        key(&mut ui, KeyCode::Enter, modifiers);
        assert!(ui.locals[&room].recipients.is_empty());
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

        assert!(ui.locals[&room].recipients.is_empty());
        assert_eq!(ui.locals[&room].text.text, "keep this draft");
        assert!(ui.submissions.is_empty());
        assert!(ui.pending.is_empty());
        assert!(ui.error.is_none());

        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
        key(&mut ui, KeyCode::Enter, modifiers);

        let [submission] = ui.submissions.as_slice() else {
            panic!("explicitly selected recipient should receive exactly one submission");
        };
        assert_eq!(submission.draft.recipient_ids, [agent].into());
        assert_eq!(submission.draft.text, "keep this draft");
        assert!(ui.locals[&room].text.text.is_empty());
    }
}

#[test]
fn composer_autosave_and_save_errors_do_not_title_the_composer() {
    let (mut ui, room, _) = fixture();
    key(&mut ui, KeyCode::Char('x'), KeyModifiers::NONE);
    assert!(
        ui.pending.is_empty(),
        "keystrokes must debounce SetDraftText instead of queueing immediately"
    );
    ui.flush_due_drafts(std::time::Instant::now() + drafts::DRAFT_SAVE_DEBOUNCE);
    assert!(ui.pending.iter().any(|pending| {
        matches!(&pending.command, BusCommand::SetDraftText(id, text) if *id == room && text == "x")
    }), "typing must still autosave after debounce");
    assert!(!room_screen(&mut ui, 100, 30).contains("Saving"));
    ui.error = Some("Could not save: disk full".into());
    assert!(!room_screen(&mut ui, 100, 30).contains("Could not save: disk full"));
}

#[test]
fn composer_grows_with_newlines_and_wrapping_then_shrinks_after_deletion() {
    let (mut ui, room, _) = fixture();
    ui.compute_view(100, 30);
    let compact = composer_rect(&ui);
    for _ in 0..7 {
        key(&mut ui, KeyCode::Enter, KeyModifiers::SHIFT);
    }
    ui.compute_view(100, 30);
    let grown = composer_rect(&ui);
    assert_eq!(grown.height, 8, "every new blank line gets space");
    assert!(grown.y < compact.y);
    assert_eq!(grown.bottom(), compact.bottom());
    for _ in 0..7 {
        key(&mut ui, KeyCode::Backspace, KeyModifiers::NONE);
    }
    ui.compute_view(100, 30);
    assert_eq!(composer_rect(&ui), compact);
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert(&"界".repeat(150));
    ui.compute_view(100, 30);
    assert_eq!(composer_rect(&ui).height, 5, "wide wrapped text grows too");
    ui.compute_view(80, 30);
    assert!(
        composer_rect(&ui).height > 5,
        "resizing recomputes visual rows"
    );
}

#[test]
fn composer_uses_full_height_and_toggle_preserves_draft_and_recipients() {
    let (mut ui, room, agent) = fixture();
    let draft = (0..80)
        .map(|n| format!("line-{n:02}\n"))
        .collect::<String>();
    ui.locals.get_mut(&room).unwrap().text.insert(&draft);
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    room_screen(&mut ui, 100, 30);
    let full = composer_rect(&ui);
    assert_eq!(
        full.height,
        30 - ui.view.recipient_bar.height - 4,
        "use every row below the recipient chips and borders"
    );
    assert!(full.bottom() <= 28);
    key(
        &mut ui,
        KeyCode::Char('e'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    room_screen(&mut ui, 100, 30);
    assert_eq!(composer_rect(&ui).height, 3);
    key(
        &mut ui,
        KeyCode::Char('e'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    room_screen(&mut ui, 100, 30);
    assert_eq!(composer_rect(&ui), full);
    assert_eq!(ui.locals[&room].text.text, draft);
    assert_eq!(ui.locals[&room].recipients, [agent].into());
    key(&mut ui, KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert!(room_screen(&mut ui, 100, 30).contains("[x] author"));
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(ui.submissions.len(), 1);
}

#[test]
fn composer_page_keys_scroll_without_editing_and_typing_returns_to_caret() {
    let (mut ui, room, _) = fixture();
    let draft = (0..90)
        .map(|n| format!("draft-{n:02}\n"))
        .collect::<String>();
    ui.locals.get_mut(&room).unwrap().text.insert(&draft);
    let bottom = room_screen(&mut ui, 100, 30);
    assert!(bottom.contains("draft-89"));
    key(&mut ui, KeyCode::PageUp, KeyModifiers::NONE);
    let previous = room_screen(&mut ui, 100, 30);
    assert_ne!(previous, bottom, "Page Up must move the draft viewport");
    assert!(!previous.contains("draft-89"));
    assert!(ui.cursor().is_none(), "do not show a fake cursor offscreen");
    assert_eq!(ui.locals[&room].text.text, draft);
    assert_eq!(ui.locals[&room].text.cursor, draft.len());
    assert_eq!(
        ui.main_scroll, 0,
        "draft scrolling is separate from replies"
    );
    key(&mut ui, KeyCode::PageDown, KeyModifiers::NONE);
    assert!(room_screen(&mut ui, 100, 30).contains("draft-89"));
    for _ in 0..10 {
        key(&mut ui, KeyCode::PageUp, KeyModifiers::NONE);
        ui.compute_view(100, 30);
    }
    assert!(room_screen(&mut ui, 100, 30).contains("draft-00"));
    key(&mut ui, KeyCode::Char('x'), KeyModifiers::NONE);
    assert!(room_screen(&mut ui, 100, 30).contains("draft-89"));
    assert!(ui.cursor().is_some());
    assert_eq!(ui.locals[&room].text.text, format!("{draft}x"));
    for (cols, rows) in [(60, 12), (100, 45)] {
        room_screen(&mut ui, cols, rows);
        let rect = composer_rect(&ui);
        let cursor = ui.cursor().unwrap();
        assert!(rect.bottom() < rows);
        assert!(rect.contains((cursor.x, cursor.y).into()));
    }
}

#[test]
fn consecutive_sends_keep_checked_recipients_and_queue_the_successor() {
    // Resetting persisted recipients after Submit breaks the second Enter even
    // though the actual UI still shows the same checked recipient.
    fn process_commands(ui: &mut BusUi, state: &mut BusState) {
        ui.settle();
        while let Some(pending) = ui.pending.front().cloned() {
            let result = match pending.command {
                BusCommand::SetDraftText(room, text) => state.set_draft_text(room, &text),
                BusCommand::SetRecipients(room, ids) => state.set_draft_recipients(room, ids),
                BusCommand::Submit(room, draft) => {
                    state.submit_draft_exact(room, draft, 10, false, None).map(|_| ())
                }
                command => panic!("unexpected command: {command:?}"),
            };
            ui.receive_event(BusEvent::CommandFinished {
                command_id: pending.id,
                result: result.map_err(|error| error.to_string()),
            });
            ui.receive_snapshot(Arc::new(BusSnapshot {
                state: state.clone(),
                revision: pending.id,
                last_command_id: pending.id,
                error: None,
            }));
            ui.settle();
        }
    }

    let (mut ui, room, agent) = fixture();
    let mut state = ui.snapshot.state.clone();
    let file = std::path::PathBuf::from("/project/context.md");
    state.attach_file(room, file.clone()).unwrap();
    ui.receive_snapshot(Arc::new(BusSnapshot {
        state: state.clone(),
        revision: 1,
        last_command_id: 0,
        error: None,
    }));
    state
        .set_agent_runtime_identity(
            agent,
            AgentRuntimeIdentity {
                launch_id: Some("launch".into()),
                ..Default::default()
            },
        )
        .unwrap();
    key(&mut ui, KeyCode::Char('p'), KeyModifiers::CONTROL);
    key(&mut ui, KeyCode::Down, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    for text in ["first prompt", "queued successor"] {
        ui.input(
            &RawInputEvent::Paste(text.into()),
            false,
            &mut Default::default(),
        );
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        process_commands(&mut ui, &mut state);
        assert!(ui.error.is_none(), "send failed: {:?}", ui.error);
        assert!(ui.locals[&room].text.text.is_empty());
        assert_eq!(ui.locals[&room].recipients, [agent].into());
        assert!(state.room(room).unwrap().draft.text.is_empty());
        assert!(state.room(room).unwrap().draft.files.is_empty());
        if text == "first prompt" {
            let first = state.queued_requests(agent)[0];
            assert_eq!(
                state.request(first).unwrap().prompt.files,
                vec![file.clone()]
            );
            state.begin_submission(first, "launch", 0).unwrap();
            state
                .record_submission(
                    first,
                    SubmissionOutcome::Confirmed {
                        provider_session_id: Some("session".into()),
                        provider_turn_id: Some("turn".into()),
                    },
                )
                .unwrap();
        }
    }
    let first = state.agent(agent).unwrap().current_request.unwrap();
    assert_eq!(state.request(first).unwrap().phase, RequestPhase::Active);
    assert_eq!(state.request(first).unwrap().prompt.text, "first prompt");
    assert_eq!(state.queued_requests(agent).len(), 1);
    let next = state.request(state.queued_requests(agent)[0]).unwrap();
    assert_eq!(next.phase, RequestPhase::Queued);
    assert_eq!(next.prompt.text, "queued successor");
    assert_eq!(next.prompt.recipient_ids, [agent].into());
    assert!(next.prompt.files.is_empty());
    assert_eq!(
        state.room(room).unwrap().draft.recipient_ids,
        [agent].into()
    );
    assert_eq!(ui.snapshot.state, state);
}

#[test]
fn slow_accept_clears_sent_text_and_a_second_enter_sends_only_the_new_draft() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    ui.input(
        &RawInputEvent::Paste("first message".into()),
        false,
        &mut Default::default(),
    );

    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

    assert_eq!(ui.locals[&room].text.text, "");
    assert_eq!(
        ui.pending
            .iter()
            .filter(|pending| matches!(pending.command, BusCommand::Submit(..)))
            .count(),
        1,
        "Enter must queue its submit without waiting for draft autosaves"
    );
    let pending = room_screen(&mut ui, 100, 30);
    assert!(pending.contains("first message"), "{pending}");
    assert!(!pending.contains("[pending]"), "{pending}");

    ui.input(
        &RawInputEvent::Paste("second message".into()),
        false,
        &mut Default::default(),
    );
    assert_eq!(ui.locals[&room].text.text, "second message");
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

    assert_eq!(ui.locals[&room].text.text, "");
    assert_eq!(
        ui.pending
            .iter()
            .filter(|pending| matches!(pending.command, BusCommand::Submit(..)))
            .count(),
        2,
        "a second Enter must never be ignored or reuse the first message"
    );
}

#[test]
fn failed_slow_send_marks_history_failed_and_restores_sent_text_before_new_typing() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    ui.input(
        &RawInputEvent::Paste("recover me".into()),
        false,
        &mut Default::default(),
    );
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    ui.input(
        &RawInputEvent::Paste("new draft".into()),
        false,
        &mut Default::default(),
    );
    let submit = ui
        .pending
        .iter()
        .find(|pending| matches!(pending.command, BusCommand::Submit(..)))
        .expect("submit is queued synchronously")
        .id;
    let earlier = ui
        .pending
        .iter()
        .filter(|pending| pending.id < submit)
        .map(|pending| pending.id)
        .collect::<Vec<_>>();
    for command_id in earlier {
        ui.receive_event(BusEvent::CommandFinished {
            command_id,
            result: Ok(()),
        });
    }

    ui.receive_event(BusEvent::CommandFinished {
        command_id: submit,
        result: Err("coordinator unavailable".into()),
    });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = submit;
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();

    assert_eq!(ui.locals[&room].text.text, "recover me\nnew draft");
    let failed = room_screen(&mut ui, 100, 30);
    assert!(failed.contains("recover me"), "{failed}");
    assert!(failed.contains("[failed]"), "{failed}");
}

#[test]
fn multiline_send_and_attachments_leave_the_composer_before_acknowledgement() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    let path = std::path::PathBuf::from("/project/context.md");
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.attach_file(room, path).unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.input(
        &RawInputEvent::Paste("first line\nsecond line".into()),
        false,
        &mut Default::default(),
    );

    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

    assert_eq!(ui.locals[&room].text.text, "");
    let pending = room_screen(&mut ui, 100, 30);
    assert!(pending.contains("first line"), "{pending}");
    assert!(pending.contains("second line"), "{pending}");
    assert!(pending.contains("context.md"), "{pending}");
    assert!(!pending.contains("[pending]"), "{pending}");
}

#[test]
fn switching_rooms_mid_send_preserves_the_new_draft_and_pending_history() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    let mut snapshot = (*ui.snapshot).clone();
    let other = snapshot.state.create_room("other").unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.input(
        &RawInputEvent::Paste("send from first room".into()),
        false,
        &mut Default::default(),
    );
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

    ui.open_room(other);
    ui.input(
        &RawInputEvent::Paste("other room draft".into()),
        false,
        &mut Default::default(),
    );
    ui.open_room(room);

    assert_eq!(ui.locals[&room].text.text, "");
    assert_eq!(ui.locals[&other].text.text, "other room draft");
    let pending = room_screen(&mut ui, 100, 30);
    assert!(pending.contains("send from first room"), "{pending}");
    assert!(!pending.contains("[pending]"), "{pending}");
}

#[test]
fn wrap_ranges_break_between_words_and_cover_every_source_byte() {
    let text = "hello world\nabcdefghij 界界xy";
    let rows: Vec<_> = render::wrap_ranges(text, 5)
        .into_iter()
        .map(|range| &text[range])
        .collect();
    assert_eq!(rows, ["hello ", "world", "abcde", "fghij ", "界界", "xy"]);
    assert_eq!(rows.concat(), text.replace('\n', ""));
}

#[test]
fn composer_wraps_whole_words_and_places_the_caret_on_the_wrapped_row() {
    let (mut ui, room, _) = fixture();
    ui.compute_view(100, 30);
    let width = usize::from(composer_rect(&ui).width);
    let filler = "a".repeat(width - 3);
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert(&format!("{filler} hello world"));
    assert_eq!(
        composer_rows(&mut ui, 100, 30)[..2],
        [filler, "hello world".into()]
    );
    let rect = composer_rect(&ui);
    let cursor = ui.cursor().unwrap();
    assert_eq!((cursor.x, cursor.y), (rect.x + 11, rect.y + 1));
    // The caret before a wrapped word sits where that word starts.
    ui.locals.get_mut(&room).unwrap().text.cursor = width - 2;
    ui.compute_view(100, 30);
    let cursor = ui.cursor().unwrap();
    assert_eq!((cursor.x, cursor.y), (rect.x, rect.y + 1));
}

#[test]
fn pending_text_commands_coalesce_without_overwriting_the_inflight_generation() {
    let (mut ui, room, _) = fixture();
    ui.locals.get_mut(&room).unwrap().text.insert("a");
    ui.text_changed(room);
    ui.flush_all_drafts();
    ui.pending.front_mut().unwrap().enqueued = true;
    for _ in 0..100 {
        ui.locals.get_mut(&room).unwrap().text.insert("x");
        ui.text_changed(room);
    }
    // Debounce keeps the 100 keystrokes out of pending until flushed.
    assert_eq!(ui.pending.len(), 1);
    ui.flush_all_drafts();
    assert_eq!(ui.pending.len(), 2);
    assert!(matches!(&ui.pending[0].command,BusCommand::SetDraftText(_,text) if text=="a"));
    assert!(matches!(&ui.pending[1].command,BusCommand::SetDraftText(_,text) if text.len()==101));
}

#[test]
fn draft_room_navigation_and_all_recipients_remain_room_local() {
    let (mut ui, room, agent) = fixture();
    ui.input(
        &RawInputEvent::Paste("draft @literal".into()),
        false,
        &mut Default::default(),
    );
    ui.action(render::Action::Recipients);
    ui.action(render::Action::Recipient(None));
    assert!(ui.locals[&room].recipients.contains(&agent));
    let mut snapshot = (*ui.snapshot).clone();
    let other = snapshot.state.create_room("other").unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.open_room(other);
    assert!(ui.locals[&other].text.text.is_empty());
    assert!(ui.locals[&other].recipients.is_empty());
    ui.open_room(room);
    assert_eq!(ui.locals[&room].text.text, "draft @literal");
}

#[test]
fn storage_recovery_in_the_failed_command_batch_requeues_the_unsaved_draft() {
    let (mut ui, room, _) = fixture();
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert("retained draft");
    ui.text_changed(room);
    ui.flush_all_drafts();
    let command_id = ui.pending.front().unwrap().id;
    ui.pending.front_mut().unwrap().enqueued = true;

    // The worker can acknowledge a command while storage is paused, then
    // recover in the same loop before it publishes the resulting snapshot.
    ui.receive_event(BusEvent::CommandFinished {
        command_id,
        result: Err("Storage paused; retrying".into()),
    });
    ui.receive_event(BusEvent::StorageRecovered);
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = command_id;
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();

    assert!(
        ui.pending.iter().any(|pending| {
            matches!(&pending.command, BusCommand::SetDraftText(id, text)
                if *id == room && text == "retained draft")
        }),
        "recovery must retry the rejected local edit even before it was settled"
    );
    assert!(ui.failed.is_empty());
    assert!(ui.error.is_none());
}

#[test]
fn deleting_a_recalled_prompt_keeps_the_edit_as_the_live_draft() {
    let (mut ui, room, _) = fixture();
    ui.locals.get_mut(&room).unwrap().recall = vec![Recalled::now("previous prompt".into())];
    ui.input(
        &RawInputEvent::Paste("unfinished draft".into()),
        false,
        &mut Default::default(),
    );

    key(&mut ui, KeyCode::Up, KeyModifiers::NONE);
    assert_eq!(ui.locals[&room].text.text, "previous prompt");
    key(&mut ui, KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(ui.locals[&room].text.text, "previous promp");
    key(&mut ui, KeyCode::Down, KeyModifiers::NONE);

    assert_eq!(
        ui.locals[&room].text.text, "previous promp",
        "editing recalled text must end recall navigation, as typing does"
    );
    assert_eq!(ui.locals[&room].history_index, None);
}

#[test]
fn deleting_the_line_continuation_marker_restores_enter_to_send() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    ui.input(
        &RawInputEvent::Paste("ready to send".into()),
        false,
        &mut Default::default(),
    );

    key(&mut ui, KeyCode::Char('\\'), KeyModifiers::NONE);
    key(&mut ui, KeyCode::Backspace, KeyModifiers::NONE);
    assert_eq!(ui.locals[&room].text.text, "ready to send");
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);

    assert_eq!(ui.locals[&room].text.text, "");
    assert_eq!(ui.submissions.len(), 1);
}

#[test]
fn pending_send_leaves_the_status_line_under_the_composer_empty() {
    let (mut ui, room, _) = fixture();
    ui.open_room(room);
    ui.locals
        .get_mut(&room)
        .unwrap()
        .text
        .insert("ready to send");
    let idle = room_screen(&mut ui, 100, 30);
    ui.queue(
        BusCommand::Submit(room, Draft::default()),
        Effect::Submit,
    );
    let pending = room_screen(&mut ui, 100, 30);
    // The send is logged; flashing a status row for it only moves the composer.
    assert_eq!(pending, idle);
}

#[test]
fn composer_pending_attachment_is_consumed_by_one_send() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    let path = std::path::PathBuf::from("/project/context.md");
    ui.queue(
        BusCommand::AttachFile(room, path.display().to_string()),
        Effect::Files(room),
    );
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    let sent = ui.pending.iter().find_map(|pending| match &pending.command {
        BusCommand::Submit(_, draft) => Some(draft.clone()),
        _ => None,
    }).expect("the attachment-only message must be queued");
    assert_eq!(sent.files, vec![path]);
    assert!(ui.current_draft_files(room).is_empty(),
        "an attachment captured by Enter is no longer a current draft attachment");
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(ui.pending.iter().filter(|pending| matches!(pending.command, BusCommand::Submit(..))).count(), 1,
        "an empty second Enter must not send the pending attachment again");
}

#[test]
fn composer_renders_failed_history_after_rejection() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    ui.input(&RawInputEvent::Paste("recover this message".into()), false, &mut Default::default());
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    let before = room_screen(&mut ui, 100, 30);
    assert!(before.contains("recover this message"), "{before}");
    assert!(!before.contains("[pending]"), "{before}");
    ui.input(&RawInputEvent::Paste("later typing".into()), false, &mut Default::default());
    let submit = ui.pending.iter().find(|pending| matches!(pending.command, BusCommand::Submit(..))).unwrap().id;
    let earlier = ui.pending.iter().filter(|pending| pending.id < submit).map(|pending| pending.id).collect::<Vec<_>>();
    for command_id in earlier {
        ui.receive_event(BusEvent::CommandFinished { command_id, result: Ok(()) });
    }
    ui.receive_event(BusEvent::CommandFinished { command_id: submit, result: Err("coordinator unavailable".into()) });
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.last_command_id = submit;
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.settle();
    assert_eq!(ui.locals[&room].text.text, "recover this message\nlater typing");
    let after = room_screen(&mut ui, 100, 30);
    assert!(after.contains("[failed]"), "the rendered history must mark the rejected submission as failed:\n{after}");
    assert!(!after.contains("[pending]"), "{after}");
}

#[test]
fn composer_removed_attachment_is_excluded_from_the_next_send() {
    let (mut ui, room, agent) = fixture();
    ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
    let path = std::path::PathBuf::from("/project/context.md");
    let mut snapshot = (*ui.snapshot).clone();
    snapshot.state.attach_file(room, path.clone()).unwrap();
    ui.receive_snapshot(Arc::new(snapshot));
    ui.action(render::Action::RemoveFile(path));
    ui.input(&RawInputEvent::Paste("text without the removed file".into()), false, &mut Default::default());
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    let sent = ui.pending.iter().find_map(|pending| match &pending.command {
        BusCommand::Submit(_, draft) => Some(draft),
        _ => None,
    }).expect("the message must be queued");
    assert!(sent.files.is_empty(), "the exact payload must exclude a file the user removed: {:?}", sent.files);
}

#[test]
fn composer_pending_attachment_uses_the_validated_canonical_path() {
    const CHILD_HOME: &str = "BUS_COMPOSER_ATTACHMENT_TEST_HOME";
    let Some(private_home) = std::env::var_os(CHILD_HOME) else {
        let home = crate::utils::test_temp::unique_temp_path("bus-composer-home");
        std::fs::create_dir(&home).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "client::rooms::tests::composer_pending_attachment_uses_the_validated_canonical_path",
                "--test-threads=1",
            ])
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env(CHILD_HOME, &home)
            .output()
            .unwrap();
        std::fs::remove_dir_all(home).unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed"));
        return;
    };
    let home = std::path::PathBuf::from(private_home);
    assert_eq!(std::env::home_dir().unwrap(), home);
    let (ui, room, agent) = fixture();
    let mut seed = ui.snapshot.state.clone();
    seed.set_draft_recipients(room, [agent]).unwrap();
    let dir = crate::utils::test_temp::unique_temp_path("bus-composer-pending-path");
    let fixture_dir = home.join("attachments");
    std::fs::create_dir_all(&fixture_dir).unwrap();
    seed.update_agent_runtime_metadata(agent, fixture_dir.clone(), None).unwrap();
    let file = fixture_dir.join("context.md");
    std::fs::write(&file, "attachment").unwrap();
    let relative = file.strip_prefix(&home).expect("the attachment fixture is within its private HOME");
    let raw = std::path::PathBuf::from(format!("~/{}", relative.display()));
    let canonical = file.canonicalize().unwrap();
    let (handle, commands) = BusHandle::start_for_test(dir.join("data"), &seed);
    let mut ui = BusUi::new(handle.snapshot().unwrap());
    ui.handle = Some(handle);
    ui.queue(BusCommand::AttachFile(room, raw.display().to_string()), Effect::Files(room));
    key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
    let started = std::time::Instant::now();
    while !ui.pending.is_empty() && started.elapsed() < std::time::Duration::from_secs(5) {
        ui.tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let actual = ui.snapshot.state.requests().map(|request| request.prompt.files.clone()).collect::<Vec<_>>();
    let settled = ui.pending.is_empty();
    ui.queue(BusCommand::Shutdown, Effect::None);
    let stop = std::time::Instant::now();
    while !ui.pending.is_empty() && stop.elapsed() < std::time::Duration::from_secs(5) {
        ui.tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let stopped = ui.pending.is_empty();
    drop(ui);
    drop(commands);
    std::fs::remove_dir_all(dir).unwrap();
    std::fs::remove_dir_all(fixture_dir).unwrap();
    assert!(settled && stopped, "the scratch coordinator must settle and stop");
    assert_eq!(actual, vec![vec![canonical]], "pending files must use the same canonical path as acknowledged attachments");
}

#[test]
fn split_sgr_mouse_report_across_a_read_boundary_stays_out_of_the_composer() {
    let (mut ui, room, _) = fixture();
    let mut framer = crate::protocol::keys::host::RawInputByteFramer::for_host_input();
    // The Unix reader idle-flushes twice when the first flush emits nothing.
    assert!(framer.push(b"\x1b[<35").is_empty());
    assert!(framer.flush_timeout().is_empty());
    assert!(framer.flush_timeout().is_empty());
    let mut chunks = framer.push(b";122;5M\x1b[<35;117;7M\x1b[<35;112;8M");
    chunks.extend(framer.flush_timeout());
    for chunk in chunks {
        for event in crate::protocol::keys::host::parse_raw_input_bytes_sync(&chunk) {
            ui.input(&event, false, &mut Default::default());
        }
    }
    assert_eq!(
        ui.locals[&room].text.text, "",
        "a split SGR mouse report must not be typed into the composer"
    );
    key(&mut ui, KeyCode::Char('a'), KeyModifiers::NONE);
    assert_eq!(ui.locals[&room].text.text, "a");
}
