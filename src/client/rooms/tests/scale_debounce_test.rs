//! Scale-invariant UI hot-path & draft-debounce isolation tests.
use super::*;
use crate::messaging::model::scale_complexity_test::{measure_us, seeded_state};
use std::time::{Duration, Instant};

#[test]
fn receive_snapshot_and_ringing_are_independent_of_archived_history_size() {
    let (small_base, master_s, agent_s) = seeded_state(500, 100);
    let (large_base, master_l, agent_l) = seeded_state(50_000, 10_000);

    let mut small_next = small_base.clone();
    small_next.set_draft_text(master_s, "draft").unwrap();
    let mut large_next = large_base.clone();
    large_next.set_draft_text(master_l, "draft").unwrap();

    let mut small_msg = small_base.clone();
    small_msg
        .post_to_developer(
            master_s,
            agent_s,
            "update for you".into(),
            vec![],
            5_000_000,
        )
        .unwrap();
    let mut large_msg = large_base.clone();
    large_msg
        .post_to_developer(
            master_l,
            agent_l,
            "update for you".into(),
            vec![],
            5_000_000,
        )
        .unwrap();

    let make_ui = |state: BusState| {
        let mut ui = BusUi::new(Arc::new(BusSnapshot {
            state,
            revision: 1,
            last_command_id: 0,
            error: None,
        }));
        // Enable sound_config (as the coordinator-owning client does) so
        // receive_snapshot exercises developer_notifications + ringing_room +
        // sync_request_notices on every snapshot.
        ui.sound_config = Some(crate::utils::config::SoundConfig::default());
        ui.settings.developer_sound_enabled = false;
        ui
    };

    let mut ui_small = make_ui(small_base.clone());
    let mut ui_large = make_ui(large_base.clone());

    let small_snap_a = Arc::new(BusSnapshot {
        state: small_next.clone(),
        revision: 2,
        last_command_id: 0,
        error: None,
    });
    let small_snap_b = Arc::new(BusSnapshot {
        state: small_base.clone(),
        revision: 3,
        last_command_id: 0,
        error: None,
    });
    let large_snap_a = Arc::new(BusSnapshot {
        state: large_next.clone(),
        revision: 2,
        last_command_id: 0,
        error: None,
    });
    let large_snap_b = Arc::new(BusSnapshot {
        state: large_base.clone(),
        revision: 3,
        last_command_id: 0,
        error: None,
    });

    // Warm up once, then run 20 snapshot receptions.
    ui_small.receive_snapshot(Arc::clone(&small_snap_a));
    ui_large.receive_snapshot(Arc::clone(&large_snap_a));

    let small_recv_us = measure_us(|| {
        for i in 0..20 {
            ui_small.receive_snapshot(Arc::clone(if i % 2 == 0 {
                &small_snap_b
            } else {
                &small_snap_a
            }));
        }
    });
    let large_recv_us = measure_us(|| {
        for i in 0..20 {
            ui_large.receive_snapshot(Arc::clone(if i % 2 == 0 {
                &large_snap_b
            } else {
                &large_snap_a
            }));
        }
    });

    // Ringing check on a new agent message with 50,000 archived records.
    let small_ring_us = measure_us(|| {
        for _ in 0..20 {
            assert_eq!(ring::ringing_room(&small_base, &small_msg), Some(master_s));
        }
    });
    let large_ring_us = measure_us(|| {
        for _ in 0..20 {
            assert_eq!(ring::ringing_room(&large_base, &large_msg), Some(master_l));
        }
    });

    // Up-arrow prompt recall on 50,000 archived records stays bounded (O(recent)).
    let recall_us = measure_us(|| {
        let entries = ui_large.history_entries(master_l);
        assert!(
            !entries.is_empty() && entries.len() <= 201,
            "recall must be capped, got {} entries",
            entries.len()
        );
    });

    eprintln!(
        "ui_scale_complexity(500 vs 50k archived): receive_snapshot_us=({small_recv_us}, {large_recv_us}) ringing_us=({small_ring_us}, {large_ring_us}) recall_us={recall_us}"
    );

    let large_recv_ms = large_recv_us as f64 / 20_000.0;
    let large_ring_ms = large_ring_us as f64 / 20_000.0;
    assert!(
        large_recv_ms < 5.0,
        "receive_snapshot took {large_recv_ms:.2}ms/call on 50k archived records"
    );
    assert!(
        large_ring_ms < 5.0,
        "ringing_room took {large_ring_ms:.2}ms/call on 50k archived records"
    );
    assert!(
        recall_us < Duration::from_millis(50).as_micros() as u64,
        "history_entries took {recall_us}us on 50k archived records"
    );
    let recv_ratio = (large_recv_us.max(500) as f64) / (small_recv_us.max(500) as f64);
    assert!(
        recv_ratio < 3.0,
        "100x archive growth scaled receive_snapshot by {recv_ratio:.2}x (small={small_recv_us}us, large={large_recv_us}us)"
    );
    let ring_ratio = (large_ring_us.max(500) as f64) / (small_ring_us.max(500) as f64);
    assert!(
        ring_ratio < 3.0,
        "100x archive growth scaled ringing_room by {ring_ratio:.2}x (small={small_ring_us}us, large={large_ring_us}us)"
    );
}

#[test]
fn typing_fifty_characters_debounces_draft_saves_and_keeps_normal_tick_interval() {
    let (mut ui, room, _) = fixture();
    let start = Instant::now();
    for i in 0..50usize {
        let ch = (b'a' + (i % 26) as u8) as char;
        ui.locals
            .get_mut(&room)
            .unwrap()
            .text
            .insert(&ch.to_string());
        ui.text_changed_at(room, start + Duration::from_millis((i as u64) * 5));
    }
    assert!(
        ui.pending.is_empty(),
        "typing 50 characters must not enqueue immediate SetDraftText commands, got {:?}",
        ui.pending
    );
    assert_eq!(
        ui.tick_interval(),
        Duration::from_millis(100),
        "typing must not drop tick_interval to 10ms"
    );
    // Before debounce elapses after the last keystroke (245ms + 350ms = 595ms),
    // still nothing queued.
    assert!(!ui.flush_due_drafts(start + Duration::from_millis(500)));
    assert!(ui.pending.is_empty());

    // Once debounce elapses, exactly ONE SetDraftText with the full 50-char text is queued.
    assert!(ui.flush_due_drafts(start + Duration::from_millis(600)));
    assert_eq!(ui.pending.len(), 1);
    assert!(matches!(
        &ui.pending[0].command,
        BusCommand::SetDraftText(id, text) if *id == room && text.len() == 50
    ));
}

#[test]
fn debounced_draft_flushes_immediately_on_room_switch_quit_and_submit() {
    // 1. Room switch flushes unsent draft immediately.
    {
        let (mut ui, room, _) = fixture();
        let mut snapshot = (*ui.snapshot).clone();
        let other = snapshot.state.create_room("other").unwrap();
        ui.receive_snapshot(Arc::new(snapshot));
        for ch in "hello".chars() {
            key(&mut ui, KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert!(ui.pending.is_empty());
        ui.open_room(other);
        assert!(ui.pending.iter().any(|p| matches!(
            &p.command,
            BusCommand::SetDraftText(id, text) if *id == room && text == "hello"
        )));
    }
    // 2. Ctrl+Q / request_quit flushes unsent draft immediately so no draft is lost.
    {
        let (mut ui, room, _) = fixture();
        for ch in "save on quit".chars() {
            key(&mut ui, KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert!(ui.pending.is_empty());
        ui.request_quit();
        assert!(ui.pending.iter().any(|p| matches!(
            &p.command,
            BusCommand::SetDraftText(id, text) if *id == room && text == "save on quit"
        )));
    }
    // 3. Submit sends the exact typed draft immediately without needing a prior SetDraftText.
    {
        let (mut ui, room, agent) = fixture();
        ui.locals.get_mut(&room).unwrap().recipients.insert(agent);
        for ch in "send now".chars() {
            key(&mut ui, KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert!(ui.pending.is_empty());
        key(&mut ui, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(ui.pending.len(), 1);
        assert!(matches!(
            &ui.pending[0].command,
            BusCommand::Submit(id, draft) if *id == room && draft.text == "send now"
        ));
        assert!(
            ui.locals[&room].draft_flush_at.is_none(),
            "submitting clears any pending draft debounce for the room"
        );
    }
}

fn displayed(state: BusState) -> BusUi {
    BusUi::new(Arc::new(BusSnapshot {
        state,
        revision: 1,
        last_command_id: 0,
        error: None,
    }))
}

#[test]
fn delayed_snapshot_rings_for_an_archived_post_preceding_a_developer_message() {
    let (before, room, agent) = seeded_state(0, 0);
    let mut after = before.clone();
    after
        .post_to_developer(room, agent, "report".into(), vec![], 4_000_000)
        .unwrap();
    after
        .submit_message_from(
            room,
            Draft {
                text: "another task".into(),
                files: vec![],
                recipient_ids: [agent].into(),
            },
            Author::Developer,
            4_000_001,
        )
        .unwrap();
    assert_eq!(ring::ringing_room(&before, &after), Some(room));
    assert!(after.archive(4_000_002 + ARCHIVE_AFTER_MS));
    assert_eq!(ring::ringing_room(&before, &after), Some(room));
}

#[test]
fn diagnostics_include_an_older_request_that_archives_after_a_newer_id() {
    let (base, room, agent) = fixture();
    let mut state = base.snapshot.state.clone();
    state.set_draft_recipients(room, [agent]).unwrap();
    state.set_draft_text(room, "longer task").unwrap();
    let old = state.submit_draft(room, 1).unwrap()[0];
    state.set_draft_text(room, "shorter task").unwrap();
    let newer = state.submit_draft(room, 2).unwrap()[0];
    state.finish_for_test(newer, "done", 3);
    assert!(state.archive(ARCHIVE_AFTER_MS + 4));
    assert!(state.live_requests().any(|request| request.id == old));
    let mut ui = displayed(state.clone());
    state
        .fail_missing_launch_directory(
            agent,
            "working directory missing".into(),
            ARCHIVE_AFTER_MS + 5,
        )
        .unwrap();
    let reason = state.request(old).unwrap().failure_reason.clone().unwrap();
    assert!(state.archive(2 * ARCHIVE_AFTER_MS + 6));
    assert!(state.live_requests().all(|request| request.id != old));
    let capture = crate::utils::logging::test_capture::Capture::default();
    let next_snap = Arc::new(BusSnapshot {
        state,
        revision: 2,
        last_command_id: 0,
        error: None,
    });
    capture.run(|| {
        ui.receive_snapshot(Arc::clone(&next_snap));
        ui.receive_snapshot(next_snap);
    });
    assert_eq!(
        capture.text().matches("bus.request.failed").count(),
        1,
        "missing or duplicate failure for request {} with reason {reason}: {}",
        old.0,
        capture.text()
    );
}

#[test]
fn up_arrow_cost_stays_bounded_when_recent_records_are_hidden() {
    fn elapsed(count: u64) -> u64 {
        let (state, room, agent) = seeded_state(0, 0);
        let mut request = state
            .live_requests()
            .find(|r| r.room_id == room)
            .unwrap()
            .clone();
        request.prompt.author = Author::Agent(agent);
        request.bus_generated = true;
        assert!(!request.visible_in_history());
        let mut archive = History::default();
        for i in 0..count {
            request.prompt.id = PromptId(4_000_000 + 2 * i);
            request.id = RequestId(4_000_001 + 2 * i);
            archive.insert(Archived::Request(Box::new(request.clone())));
        }
        let ui = displayed(state.with_history(Arc::new(archive)));
        measure_us(|| {
            for _ in 0..5 {
                std::hint::black_box(ui.history_entries(room));
            }
        })
    }
    let small = elapsed(500);
    let large = elapsed(50_000);
    assert!(
        large < small.max(500) * 4,
        "5 recalls over hidden records: 500 archived {small}us, 50000 archived {large}us"
    );
}

#[test]
fn prompt_search_finds_and_cycles_older_prompts_outside_up_arrow_window() {
    let (state, room, _) = seeded_state(2_500, 0);
    let ui = displayed(state);
    assert!(ui
        .snapshot
        .state
        .recent_room_requests(room, u64::MAX)
        .any(|r| r.prompt.text == "archived prompt 0"));
    assert!(ui
        .filtered_history(room, "archived prompt 0")
        .iter()
        .any(|text| text == "archived prompt 0"));
    let all = ui.filtered_history(room, "");
    assert!(
        all.iter().any(|s| s == "archived prompt 0"),
        "the unfiltered Ctrl+T cycle contained only {} entries",
        all.len()
    );
}

#[test]
fn comparing_a_single_archive_append_has_bounded_cost() {
    fn elapsed(count: usize) -> u64 {
        let (state, room, _) = seeded_state(count, count / 5);
        let before = state.history();
        let mut after = (**before).clone();
        let added = state
            .live_requests()
            .find(|r| r.room_id == room && r.settled())
            .unwrap()
            .clone();
        let mut notice = added.prompt.clone();
        notice.id = PromptId(8_000_000);
        after.insert(Archived::Request(Box::new(added)));
        after.insert(Archived::Notice {
            room,
            prompt: Box::new(notice),
        });
        let compare = || {
            assert_eq!(after.newly_archived_requests_since(before).len(), 1);
            assert_eq!(after.newly_archived_notices_since(before).len(), 1);
        };
        compare();
        measure_us(|| {
            for _ in 0..512 {
                compare();
            }
        })
    }
    let small = elapsed(500);
    let large = elapsed(50_000);
    assert!(
        large <= small.max(300) * 4,
        "512 one-request/one-notice deltas: 500 archived {small}us, 50000 archived {large}us"
    );
}

#[test]
fn repainting_an_unchanged_prompt_search_has_bounded_cost() {
    fn elapsed(count: usize) -> (u64, u64) {
        let (state, room, _) = seeded_state(count, 0);
        let mut ui = displayed(state);
        ui.open_room(room);
        for _ in 0..4 {
            ui.compute_view(100, 30);
        }
        let closed = measure_us(|| {
            for _ in 0..16 {
                ui.compute_view(100, 30);
            }
        });
        key(&mut ui, KeyCode::Char('t'), KeyModifiers::CONTROL);
        for ch in "archived prompt 0".chars() {
            key(&mut ui, KeyCode::Char(ch), KeyModifiers::NONE);
        }
        assert_eq!(
            ui.history_search.as_ref().unwrap().query,
            "archived prompt 0"
        );
        assert_eq!(ui.locals[&room].text.text, "archived prompt 0");
        for _ in 0..4 {
            ui.compute_view(100, 30);
        }
        let opened = measure_us(|| {
            for _ in 0..16 {
                ui.compute_view(100, 30);
            }
        });
        // A draft-only snapshot bump must not invalidate the Ctrl+T cache.
        let mut draft_snap = (*ui.snapshot).clone();
        draft_snap
            .state
            .set_draft_text(room, "other draft")
            .unwrap();
        draft_snap.revision += 1;
        ui.receive_snapshot(Arc::new(draft_snap));
        let after_draft = measure_us(|| {
            for _ in 0..16 {
                ui.compute_view(100, 30);
            }
        });
        (closed, opened.max(after_draft))
    }
    let (small_closed, small_open) = elapsed(500);
    let (large_closed, large_open) = elapsed(50_000);
    assert!(
        large_open <= small_open.max(1000) * 4,
        "16 frames with unchanged query: 500 archived {small_open}us, 50000 archived {large_open}us; closed-search controls {small_closed}us and {large_closed}us"
    );
}

#[test]
fn replacing_one_archived_recipient_preserves_the_other_recalled_prompt() {
    let (state, room, first_agent) = seeded_state(0, 0);
    let peer = state
        .agents()
        .find(|a| a.room_id == room && a.id != first_agent)
        .unwrap()
        .id;
    let mut first = state
        .live_requests()
        .find(|r| r.room_id == room && r.settled())
        .unwrap()
        .clone();
    first.id = RequestId(8_000_001);
    first.agent_id = first_agent;
    first.prompt.id = PromptId(8_000_000);
    first.prompt.text = "shared original prompt".into();
    first.prompt.recipient_ids = [first_agent, peer].into();
    let original = first.prompt.id;
    let mut second = first.clone();
    second.id = RequestId(8_000_002);
    second.agent_id = peer;
    let mut archive = History::default();
    archive.insert(Archived::Request(Box::new(first.clone())));
    archive.insert(Archived::Request(Box::new(second)));
    first.prompt.id = PromptId(8_000_003);
    first.prompt.text = "replacement prompt".into();
    archive.insert(Archived::Request(Box::new(first)));
    let ui = displayed(state.with_history(Arc::new(archive)));
    assert_eq!(ui.snapshot.state.requests_for_message(original).count(), 1);
    let entries = ui.history_entries(room);
    assert!(entries.iter().any(|s| s == "replacement prompt"));
    assert!(
        entries.iter().any(|s| s == "shared original prompt"),
        "the durable peer row remains but recall lost its text: {entries:?}"
    );
}

#[test]
fn a_replaced_archived_request_that_becomes_hidden_stays_out_of_recall() {
    use crate::messaging::storage::state_store::JsonStore;
    use std::io::Write;
    let (mut state, room, sender) = seeded_state(0, 0);
    let peer = state
        .agents()
        .find(|a| a.room_id == room && a.id != sender)
        .unwrap()
        .id;
    let text = "internal status envelope";
    let source = state
        .submit_message_from(
            room,
            Draft {
                text: text.into(),
                files: vec![],
                recipient_ids: [peer].into(),
            },
            Author::Agent(sender),
            4_000_000,
        )
        .unwrap()[0];
    state.finish_for_test(source, "done", 4_000_001);
    assert!(state.archive(4_000_002 + ARCHIVE_AFTER_MS));
    assert!(displayed(state.clone())
        .history_entries(room)
        .iter()
        .any(|v| v == text));

    let dir = crate::utils::test_temp::unique_temp_path("replaced-hidden-recall");
    std::fs::create_dir_all(&dir).unwrap();
    let state_path = dir.join("state.json");
    let store = JsonStore::new(state_path.clone());
    store.save(&state).unwrap();
    drop(store);
    let mut replacement = state.request(source).unwrap().clone();
    replacement.bus_generated = true;
    assert!(!replacement.visible_in_history());
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(dir.join("history.jsonl"))
        .unwrap();
    serde_json::to_writer(&mut file, &Archived::Request(Box::new(replacement))).unwrap();
    file.write_all(b"\n").unwrap();
    drop(file);
    let latest = JsonStore::new(state_path).load().unwrap().unwrap();
    assert!(!latest.request(source).unwrap().visible_in_history());
    let mut ui = displayed(latest);
    ui.open_room(room);
    key(&mut ui, KeyCode::Up, KeyModifiers::NONE);
    let recalled = ui.locals[&room].text.text.clone();
    let search_matches = ui.filtered_history(room, text);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        recalled != text && search_matches.is_empty(),
        "the store replayed the hidden replacement, Up recalled {recalled:?}, Ctrl+T matched {search_matches:?}"
    );
}
