//! Regression coverage for shared TUI/Feishu alert extraction. Scheduling lives in the persisted outbox.
use crate::messaging::attention::{plain_line, waiting_action};
use crate::messaging::model::{
    developer_alerts, new_developer_notifications, AgentId, Author, BusState, Provider, RoomId,
};

fn fixture() -> (BusState, RoomId, RoomId, AgentId) {
    let mut state = BusState::default();
    let master = state.ensure_master_room();
    let work = state.create_room("libtv-app").unwrap();
    let agent = state
        .create_agent(
            master,
            "libtv-app master",
            Provider::ClaudeCode,
            "/tmp".into(),
            None,
        )
        .unwrap();
    state.bind_orchestrator(agent, work).unwrap();
    (state, master, work, agent)
}

/// The TUI alert route: every developer-addressed message, tagged or not.
fn tui(before: &BusState, next: &BusState) -> Vec<String> {
    new_developer_notifications(before, next, false)
}

#[test]
fn quoted_or_empty_waiting_tags_do_not_page_from_peer_briefs() {
    for text in [
        "- It goes only to that room's bound orchestrator. Never to the developer, MASTER or Feishu. No `[waiting-on-you]`.",
        "A mid-sentence [waiting-on-you] Ask",
        "`[waiting_on_you] Ask`",
        "```\n[waiting-on-you] Ask\n```",
        "[waiting-on-you]",
        "**[waiting-on-you]**: .\n\n---",
    ] {
        let (before, master, _, agent) = fixture();
        let mut next = before.clone();
        next.submit_message_from(master, crate::messaging::model::Draft {
            text: text.into(), files: vec![], recipient_ids: [agent].into(),
        }, Author::Agent(agent), 1).unwrap();
        let mut policy = enabled();
        policy.observe(&before, &next, 1000);
        assert!(policy.take(3000).is_none(), "{text}");
        assert!(tui(&before, &next).is_empty(), "{text}");
    }
}

#[test]
fn waiting_choices_and_next_line_reach_both_alert_routes() {
    for (text, body) in [
        ("[waiting-on-you] .\n\nUnlock the phone", "Unlock the phone"),
        (
            "[waiting-on-you] Pick one:\n- **B (recommended):** Keep the API.\n- **A:** Change it.",
            "Pick one:\n- **B (recommended):** Keep the API.\n- **A:** Change it.",
        ),
    ] {
        let (before, master, _, agent) = fixture();
        let mut next = before.clone();
        next.post_to_developer(master, agent, text.into(), vec![], 1)
            .unwrap();
        let expected = format!("libtv-app master is waiting on you: {body}");
        let mut policy = enabled();
        policy.observe(&before, &next, 1000);
        assert_eq!(policy.take(3000).as_deref(), Some(expected.as_str()));
        assert_eq!(tui(&before, &next), [expected]);
        // The TUI history retains the complete original notice, independently of the alert body.
        assert_eq!(next.notices(master).last().unwrap().text, text);
    }
}

#[test]
#[cfg(unix)]
fn waiting_multiline_body_is_one_literal_feishu_text_argument() {
    use std::os::unix::fs::PermissionsExt;
    let root = crate::utils::test_temp::unique_temp_path("waiting-multiline");
    std::fs::create_dir_all(&root).unwrap();
    let script = root.join("feishu-bridge");
    std::fs::write(&script, "#!/bin/sh\nwhile [ \"$#\" -gt 0 ]; do\n  if [ \"$1\" = '--text' ]; then shift; printf '%s' \"$1\" > \"${0%/*}/text\"; break; fi\n  shift\ndone\nprintf '{\"message_id\":\"om_out\",\"chat_id\":\"oc_dm\"}'\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (before, master, _, agent) = fixture();
    let mut next = before.clone();
    next.post_to_developer(
        master,
        agent,
        "[waiting-on-you] Pick one:\n- **B:** Keep `$HOME`.\n- **A:** Change it.".into(),
        vec![],
        1,
    )
    .unwrap();
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    let body = policy.take(3000).unwrap();
    let client = crate::messaging::feishu::Client::default();
    client
        .send(
            "ou_test",
            script.to_str(),
            &body,
            "test",
            &crate::messaging::feishu::Cancellation::default(),
        )
        .unwrap();
    assert_eq!(std::fs::read_to_string(root.join("text")).unwrap(), body);
    assert!(body.contains("\n- **B:** Keep `$HOME`.\n- **A:** Change it."));
    std::fs::remove_dir_all(root).unwrap();
}

// Collect the real extractor's results without introducing a transport or scheduler.
#[derive(Default)]
struct Extracted(std::collections::VecDeque<String>);
impl Extracted {
    fn observe(&mut self, before: &BusState, next: &BusState, _: u64) {
        self.0.extend(
            developer_alerts(before, next, true)
                .into_iter()
                .map(|alert| alert.line),
        );
    }
    fn take(&mut self, _: u64) -> Option<String> {
        self.0.pop_front()
    }
}
fn enabled() -> Extracted {
    Extracted::default()
}

#[test]
fn developer_notification_to_human_keeps_following_action_lines() {
    let (before, master, _, agent) = fixture();
    let mut next = before.clone();
    next.post_to_developer(
        master,
        agent,
        "Summary\n[waiting-on-you]\n- Need Figma access\n- Grant project access too".into(),
        vec![],
        1,
    )
    .unwrap();
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &next, now);
    assert_eq!(
        policy.take(now + 2000).as_deref(),
        Some("libtv-app master is waiting on you: - Need Figma access\n- Grant project access too")
    );
    assert!(policy.take(now + 4000).is_none());
    policy.observe(&next, &next, now + 5000);
    assert!(policy.take(now + 8000).is_none());
}

#[test]
fn developer_notification_final_reply_to_developer_triggers_once() {
    let (mut before, master, _, agent) = fixture();
    before.set_draft_text(master, "status").unwrap();
    before.set_draft_recipients(master, [agent]).unwrap();
    let request = before.submit_draft(master, 1).unwrap()[0];
    let mut next = before.clone();
    next.finish_for_test(request, "Still waiting on you: Approve export", 2);
    assert_eq!(
        tui(&before, &next),
        ["libtv-app master is waiting on you: Approve export"]
    );
    assert!(tui(&next, &next).is_empty());
    // The legacy phrase is not a Feishu page; only the tag is.
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert!(policy.take(3000).is_none());
}

#[test]
fn developer_notification_includes_work_rooms_and_tagged_agent_directed_prompts() {
    let (before, master, work, agent) = fixture();
    let mut next = before.clone();
    next.post_to_developer(work, agent, "[waiting-on-you] work room".into(), vec![], 1)
        .unwrap();
    next.submit_message_from(
        master,
        crate::messaging::model::Draft {
            text: "[waiting-on-you] agent directed".into(),
            files: vec![],
            recipient_ids: [agent].into(),
        },
        Author::Agent(agent),
        2,
    )
    .unwrap();
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &next, now);
    assert_eq!(
        policy.take(now + 3000).as_deref(),
        Some("libtv-app master is waiting on you: work room")
    );
}

#[test]
fn developer_notification_full_action_is_unicode_and_control_free() {
    let (before, master, _, agent) = fixture();
    let mut next = before.clone();
    next.post_to_developer(
        master,
        agent,
        format!(
            "[waiting-on-you] {}\u{1b}\u{7}\nNext\tstep\u{7}",
            "界".repeat(130)
        ),
        vec![],
        1,
    )
    .unwrap();
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &next, now);
    let text = policy.take(now + 2000).unwrap();
    assert_eq!(
        text.split_once(": ").unwrap().1,
        format!("{}\nNext step", "界".repeat(130))
    );
    assert!(!text.chars().any(|ch| ch.is_control() && ch != '\n'));
}

#[test]
fn developer_notification_carriage_return_ends_the_preview() {
    assert_eq!(plain_line("first\rPRIVATE"), "first");
}

#[test]
fn developer_notification_archive_moves_do_not_replay_notices() {
    let (mut before, master, _, agent) = fixture();
    before
        .post_to_developer(master, agent, "[waiting-on-you] old".into(), vec![], 1)
        .unwrap();
    let mut archived = before.clone();
    assert!(archived.archive(20 * 60 * 1000));
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &archived, now);
    assert!(policy.take(now + 3000).is_none());
}

#[test]
fn developer_notification_coalesced_request_group_is_one_final() {
    let (mut before, master, _, agent) = fixture();
    before.set_draft_recipients(master, [agent]).unwrap();
    before.set_draft_text(master, "first").unwrap();
    let first = before.submit_draft(master, 1).unwrap()[0];
    before.set_draft_text(master, "second").unwrap();
    let second = before.submit_draft(master, 2).unwrap()[0];
    let mut value = serde_json::to_value(&before).unwrap();
    for request in [first, second] {
        let item = &mut value["requests"][request.0.to_string()];
        item["phase"] = serde_json::json!("completed");
        item["group"] = if request == first {
            serde_json::Value::Null
        } else {
            serde_json::json!(first.0)
        };
        item["completed_reply"] = serde_json::json!({"group":first.0, "content":{"callback_id":"done", "text":"[waiting-on-you] one answer", "received_at_ms":3, "provider_session_id":null, "provider_turn_id":null}});
        item["completed_at_ms"] = serde_json::json!(3);
    }
    let next: BusState = serde_json::from_value(value).unwrap();
    let mut policy = enabled();
    let now = 1000_u64;
    policy.observe(&before, &next, now);
    assert_eq!(
        policy.take(now + 3000).as_deref(),
        Some("libtv-app master is waiting on you: one answer")
    );
}

#[test]
fn developer_notification_typed_bus_attention_uses_identified_sender() {
    let (before, _, _, agent) = fixture();
    let mut next = before.clone();
    next.post_developer_attention(agent, "[waiting-on-you] Process exited", 1)
        .unwrap();
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &next, now);
    let text = policy.take(now + 3000).unwrap();
    assert!(text.starts_with("libtv-app master is waiting on you: "));
    assert!(text.contains("Process exited"));
}

#[test]
fn developer_notification_attention_preview_omits_internal_tag() {
    let (before, master, _, agent) = fixture();
    let mut bus_notice = before.clone();
    bus_notice
        .post_developer_attention(agent, "[waiting-on-you] Process exited", 1)
        .unwrap();
    let mut tagged_post = before.clone();
    tagged_post
        .post_to_developer(
            master,
            agent,
            format!(
                "{} [waiting-on-you] Need Figma access",
                crate::messaging::attention::TAG
            ),
            vec![],
            1,
        )
        .unwrap();
    let now = 1000_u64;
    for (next, expected) in [
        (
            bus_notice,
            "libtv-app master is waiting on you: Process exited",
        ),
        (
            tagged_post,
            "libtv-app master is waiting on you: Need Figma access",
        ),
    ] {
        let mut policy = enabled();
        policy.observe(&before, &next, now);
        assert_eq!(policy.take(now + 3000).as_deref(), Some(expected));
    }
}

#[test]
fn developer_notification_tagged_final_keeps_following_action_lines() {
    let (mut before, master, _, agent) = fixture();
    before.set_draft_text(master, "status").unwrap();
    before.set_draft_recipients(master, [agent]).unwrap();
    let request = before.submit_draft(master, 1).unwrap()[0];
    let mut value = serde_json::to_value(&before).unwrap();
    let item = &mut value["requests"][request.0.to_string()];
    item["phase"] = serde_json::json!("completed");
    item["completed_reply"] = serde_json::json!({"group":request.0, "content":{"callback_id":"done", "text":format!("{}\n[waiting-on-you]\nNeed Figma access\nGrant project access too", crate::messaging::attention::TAG), "received_at_ms":2, "provider_session_id":null, "provider_turn_id":null}});
    item["completed_at_ms"] = serde_json::json!(2);
    let next: BusState = serde_json::from_value(value).unwrap();
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &next, now);
    assert_eq!(
        policy.take(now + 3000).as_deref(),
        Some("libtv-app master is waiting on you: Need Figma access\nGrant project access too")
    );
}

#[test]
fn developer_notification_attention_marker_preserves_full_action() {
    let (before, _, _, agent) = fixture();
    let mut next = before.clone();
    next.post_developer_attention(agent, &format!("[waiting-on-you] {}", "界".repeat(130)), 1)
        .unwrap();
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &next, now);
    assert_eq!(
        policy.take(now + 3000),
        Some(format!(
            "libtv-app master is waiting on you: {}",
            "界".repeat(130)
        ))
    );
}

#[test]
fn developer_notification_non_attention_author_can_use_waiting_tag() {
    let (mut before, master, _, _) = fixture();
    let ordinary = before
        .create_agent(
            master,
            "plain sender",
            Provider::ClaudeCode,
            "/tmp".into(),
            None,
        )
        .unwrap();
    let mut next = before.clone();
    next.post_to_developer(
        master,
        ordinary,
        format!(
            "{} [waiting-on-you] quoted literally",
            crate::messaging::attention::TAG
        ),
        vec![],
        1,
    )
    .unwrap();
    let now = 1000_u64;
    let mut policy = enabled();
    policy.observe(&before, &next, now);
    assert_eq!(
        policy.take(now + 3000).as_deref(),
        Some("plain sender is waiting on you: quoted literally")
    );
}

#[test]
fn developer_notification_matches_tag_and_equivalent_whole_phrases() {
    for marker in [
        "[waiting-on-you]",
        "[waiting_on_you]",
        "[WAITING_ON_YOU]",
        "[WAITING-ON-YOU]",
        "[WaItInG-oN-yOu]",
        "waiting on you",
        "still waiting on you",
        "WAITING ON YOU",
        "StIlL WaItInG On YoU",
    ] {
        let (before, master, _, agent) = fixture();
        let mut next = before.clone();
        next.post_to_developer(
            master,
            agent,
            format!("Summary\n{marker}: Approve access\nGrant project access too"),
            vec![],
            1,
        )
        .unwrap();
        assert_eq!(
            tui(&before, &next),
            ["libtv-app master is waiting on you: Approve access\nGrant project access too"],
            "{marker}"
        );
        let mut policy = enabled();
        policy.observe(&before, &next, 1000);
        let paged = policy.take(3000);
        if marker.starts_with('[') {
            assert_eq!(
                paged.as_deref(),
                Some(
                    "libtv-app master is waiting on you: Approve access\nGrant project access too"
                ),
                "{marker}"
            );
        } else {
            assert!(paged.is_none(), "phrase {marker} must not page Feishu");
        }
    }
}

#[test]
fn developer_notification_untagged_peer_messages_and_partial_phrases_are_quiet() {
    for text in [
        "Need access",
        "[needs_developer_attention] Need access",
        "awaiting on you: access",
        "waiting on yourself",
        "waiting on you_all",
        "waiting on your reply",
        "界waiting on you",
        "waiting on you界",
    ] {
        let (before, master, _, agent) = fixture();
        let mut next = before.clone();
        next.submit_message_from(
            master,
            crate::messaging::model::Draft {
                text: text.into(),
                files: vec![],
                recipient_ids: [agent].into(),
            },
            Author::Agent(agent),
            1,
        )
        .unwrap();
        let mut policy = enabled();
        let now = 1000_u64;
        policy.observe(&before, &next, now);
        assert!(policy.take(now + 3000).is_none(), "{text}");
    }
}

#[test]
fn developer_notification_untagged_direct_messages_stay_out_of_feishu() {
    let (before, master, _, agent) = fixture();
    let mut next = before.clone();
    next.post_to_developer(master, agent, "Untagged".into(), vec![], 1)
        .unwrap();
    next.post_to_developer(master, agent, "[waiting-on-you] Approve".into(), vec![], 2)
        .unwrap();
    next.post_to_developer(master, agent, "Untagged too".into(), vec![], 3)
        .unwrap();
    assert_eq!(
        tui(&before, &next),
        [
            "libtv-app master to you: Untagged",
            "libtv-app master is waiting on you: Approve",
            "libtv-app master to you: Untagged too"
        ]
    );
    // Feishu carries only the tagged hard blocker.
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert_eq!(
        policy.take(3000).as_deref(),
        Some("libtv-app master is waiting on you: Approve")
    );
}

#[test]
fn developer_notification_untagged_bus_attention_is_quiet() {
    let (before, _, _, agent) = fixture();
    let mut next = before.clone();
    next.post_developer_attention(agent, "Process exited", 1)
        .unwrap();
    let mut policy = enabled();
    let now = 1000_u64;
    policy.observe(&before, &next, now);
    assert!(policy.take(now + 3000).is_none());
}

#[test]
fn developer_notification_untagged_final_is_quiet() {
    let (mut before, master, _, agent) = fixture();
    before.set_draft_text(master, "status").unwrap();
    before.set_draft_recipients(master, [agent]).unwrap();
    let request = before.submit_draft(master, 1).unwrap()[0];
    let mut value = serde_json::to_value(&before).unwrap();
    let item = &mut value["requests"][request.0.to_string()];
    item["phase"] = serde_json::json!("completed");
    item["completed_reply"] = serde_json::json!({"group":request.0, "content":{"callback_id":"done", "text":"Complete", "received_at_ms":2, "provider_session_id":null, "provider_turn_id":null}});
    item["completed_at_ms"] = serde_json::json!(2);
    let next: BusState = serde_json::from_value(value).unwrap();
    let mut policy = enabled();
    let now = 1000_u64;
    policy.observe(&before, &next, now);
    assert!(policy.take(now + 3000).is_none());
}

#[test]
fn developer_notification_markdown_bold_phrase_heading_previews_the_next_bullet() {
    let (before, master, _, agent) = fixture();
    let mut next = before.clone();
    next.post_to_developer(
        master,
        agent,
        "Gate passed.\n\n**Waiting on you:**\n- Approve claude-dev's push of feat/gallery".into(),
        vec![],
        1,
    )
    .unwrap();
    let text = tui(&before, &next).join("\n");
    assert!(
        text.contains("Approve claude-dev's push of feat/gallery"),
        "{text}"
    );
}

#[test]
fn developer_notification_markdown_markers_preserve_the_action() {
    for (message, expected) in [
        ("**[waiting-on-you]**\n- Approve", "- Approve"),
        ("**waiting on you**: Approve", "Approve"),
        ("__[waiting-on-you]__\n- Approve", "- Approve"),
        ("[waiting-on-you] _identifier", "_identifier"),
        ("[waiting-on-you] * Approve", "* Approve"),
    ] {
        assert_eq!(waiting_action(message), Some(expected), "{message}");
    }
}

#[test]
fn notify_you_worker_posts_and_tagged_peer_messages_in_every_room() {
    let (before, master, work, orchestrator) = fixture();
    let mut before = before;
    let worker = before
        .create_agent(work, "worker", Provider::Codex, "/tmp".into(), None)
        .unwrap();
    for room in [master, work] {
        let mut next = before.clone();
        next.post_to_developer(room, worker, "Decide release timing".into(), vec![], 1)
            .unwrap();
        assert_eq!(
            tui(&before, &next),
            ["worker to you: Decide release timing"]
        );
        let mut policy = enabled();
        policy.observe(&before, &next, 1000);
        assert!(
            policy.take(3000).is_none(),
            "untagged posts stay in the TUI"
        );
    }
    let mut next = before.clone();
    next.submit_message_from(
        work,
        crate::messaging::model::Draft {
            text: "[waiting-on-you] Approve access".into(),
            files: vec![],
            recipient_ids: [orchestrator].into(),
        },
        Author::Agent(worker),
        1,
    )
    .unwrap();
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert_eq!(
        policy.take(3000).as_deref(),
        Some("worker is waiting on you: Approve access")
    );
}

#[test]
fn notify_you_tagged_worker_final_to_an_agent_notifies_once() {
    let (mut before, _, work, orchestrator) = fixture();
    let worker = before
        .create_agent(work, "worker", Provider::Codex, "/tmp".into(), None)
        .unwrap();
    let request = before
        .submit_message_from(
            work,
            crate::messaging::model::Draft {
                text: "Inspect".into(),
                files: vec![],
                recipient_ids: [worker].into(),
            },
            Author::Agent(orchestrator),
            1,
        )
        .unwrap()[0];
    let mut value = serde_json::to_value(&before).unwrap();
    let item = &mut value["requests"][request.0.to_string()];
    item["phase"] = serde_json::json!("completed");
    item["completed_reply"] = serde_json::json!({"group":request.0, "content":{"callback_id":"done", "text":"[waiting-on-you] Decide release", "received_at_ms":2, "provider_session_id":null, "provider_turn_id":null}});
    item["completed_at_ms"] = serde_json::json!(2);
    let next: BusState = serde_json::from_value(value).unwrap();
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert_eq!(
        policy.take(3000).as_deref(),
        Some("worker is waiting on you: Decide release")
    );
    policy.observe(&next, &next, 4000);
    assert!(policy.take(6000).is_none());
}

#[test]
fn notify_you_developer_own_tagged_prompt_never_notifies() {
    let (before, _, work, agent) = fixture();
    let mut next = before.clone();
    next.submit_message_from(
        work,
        crate::messaging::model::Draft {
            text: "[waiting-on-you] Developer text".into(),
            files: vec![],
            recipient_ids: [agent].into(),
        },
        Author::Developer,
        1,
    )
    .unwrap();
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert!(policy.take(4000).is_none());
}

#[test]
fn notify_you_forwarded_worker_reply_and_ack_do_not_repeat_the_alert() {
    let (mut before, _, work, orchestrator) = fixture();
    let worker = before
        .create_agent(work, "worker", Provider::Codex, "/tmp".into(), None)
        .unwrap();
    let request = before
        .submit_message_from(
            work,
            crate::messaging::model::Draft {
                text: "Inspect".into(),
                files: vec![],
                recipient_ids: [worker].into(),
            },
            Author::Agent(orchestrator),
            1,
        )
        .unwrap()[0];
    let mut value = serde_json::to_value(&before).unwrap();
    let item = &mut value["requests"][request.0.to_string()];
    item["phase"] = serde_json::json!("completed");
    item["completed_at_ms"] = serde_json::json!(2);
    let mut next: BusState = serde_json::from_value(value).unwrap();
    assert!(next.request(request).unwrap().reply().is_none());
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert!(
        policy.take(3000).is_none(),
        "a captured turn final is not forwarded and does not alert"
    );
    let settled = next.clone();
    assert!(!next
        .route_worker_replies(5000, &std::collections::BTreeSet::new())
        .unwrap());
    policy.observe(&settled, &next, 5000);
    assert!(
        policy.take(8000).is_none(),
        "nothing was forwarded, so the alert does not repeat"
    );
    assert!(next.see_worker_reply(request, orchestrator, 9000).is_err());
    policy.observe(&settled, &next, 9000);
    assert!(policy.take(12000).is_none());
}

#[test]
fn untagged_waiting_phrase_between_agents_does_not_alert_the_developer() {
    let (mut before, _, work, orchestrator) = fixture();
    let worker = before
        .create_agent(work, "worker", Provider::Codex, "/tmp".into(), None)
        .unwrap();
    let mut next = before.clone();
    // "you" here is the orchestrator the worker addresses, not the developer.
    next.submit_message_from(
        work,
        crate::messaging::model::Draft {
            text: "PR is pushed; still waiting on you for the next task".into(),
            files: vec![],
            recipient_ids: [orchestrator].into(),
        },
        Author::Agent(worker),
        1,
    )
    .unwrap();
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert_eq!(policy.take(3000), None);
}

#[test]
fn untagged_waiting_phrase_in_a_worker_final_to_an_agent_does_not_alert_the_developer() {
    let (mut before, _, work, orchestrator) = fixture();
    let worker = before
        .create_agent(work, "worker", Provider::Codex, "/tmp".into(), None)
        .unwrap();
    let request = before
        .submit_message_from(
            work,
            crate::messaging::model::Draft {
                text: "Rebase and report".into(),
                files: vec![],
                recipient_ids: [worker].into(),
            },
            Author::Agent(orchestrator),
            1,
        )
        .unwrap()[0];
    let mut value = serde_json::to_value(&before).unwrap();
    let item = &mut value["requests"][request.0.to_string()];
    item["phase"] = serde_json::json!("completed");
    item["completed_reply"] = serde_json::json!({"group":request.0, "content":{"callback_id":"done", "text":"BLOCKED: waiting on you to pick the base branch", "received_at_ms":2, "provider_session_id":null, "provider_turn_id":null}});
    item["completed_at_ms"] = serde_json::json!(2);
    let next: BusState = serde_json::from_value(value).unwrap();
    let mut policy = enabled();
    policy.observe(&before, &next, 1000);
    assert_eq!(policy.take(3000), None);
}

#[test]
fn explicit_you_mention_in_peer_traffic_alerts_but_partial_tokens_do_not() {
    let (mut before, _, work, orchestrator) = fixture();
    let worker = before
        .create_agent(work, "worker", Provider::Codex, "/tmp".into(), None)
        .unwrap();
    for (text, alerts) in [
        ("@you Please choose the rollout", true),
        ("(@YOU) choose", true),
        ("Ask @yourself", false),
        ("dev@you.example", false),
        ("@you_all", false),
    ] {
        let mut next = before.clone();
        next.submit_message_from(
            work,
            crate::messaging::model::Draft {
                text: text.into(),
                files: vec![],
                recipient_ids: [orchestrator].into(),
            },
            Author::Agent(worker),
            1,
        )
        .unwrap();
        assert_eq!(!tui(&before, &next).is_empty(), alerts, "{text}");
        let mut policy = enabled();
        policy.observe(&before, &next, 1000);
        assert!(
            policy.take(3000).is_none(),
            "@you never pages Feishu: {text}"
        );
    }
}

#[test]
fn coalesced_developer_and_peer_requests_keep_developer_phrase_context() {
    let (mut before, _, work, orchestrator) = fixture();
    let worker = before
        .create_agent(work, "worker", Provider::Codex, "/tmp".into(), None)
        .unwrap();
    let first = before
        .submit_message_from(
            work,
            crate::messaging::model::Draft {
                text: "Inspect".into(),
                files: vec![],
                recipient_ids: [worker].into(),
            },
            Author::Developer,
            1,
        )
        .unwrap()[0];
    let second = before
        .submit_message_from(
            work,
            crate::messaging::model::Draft {
                text: "Also inspect the logs".into(),
                files: vec![],
                recipient_ids: [worker].into(),
            },
            Author::Agent(orchestrator),
            2,
        )
        .unwrap()[0];
    assert!(before.coalesce_queue(first).is_some());
    let mut value = serde_json::to_value(&before).unwrap();
    for request in [first, second] {
        let item = &mut value["requests"][request.0.to_string()];
        item["phase"] = serde_json::json!("completed");
        item["completed_reply"] = serde_json::json!({"group":first.0, "content":{"callback_id":"done", "text":"Still waiting on you: Approve access", "received_at_ms":3, "provider_session_id":null, "provider_turn_id":null}});
        item["completed_at_ms"] = serde_json::json!(3);
    }
    let next: BusState = serde_json::from_value(value).unwrap();
    assert_eq!(
        tui(&before, &next),
        ["worker is waiting on you: Approve access"]
    );
}

fn send_to(
    state: &mut BusState,
    room: RoomId,
    worker: AgentId,
    author: Author,
    text: &str,
    at: u64,
) -> crate::messaging::model::RequestId {
    let draft = crate::messaging::model::Draft {
        text: text.into(),
        files: vec![],
        recipient_ids: [worker].into(),
    };
    state.submit_message_from(room, draft, author, at).unwrap()[0]
}

fn add_worker(state: &mut BusState, room: RoomId, name: &str) -> AgentId {
    state
        .create_agent(room, name, Provider::Codex, "/tmp".into(), None)
        .unwrap()
}

fn reload_without_worker_events(state: &BusState) -> BusState {
    let mut doc = serde_json::to_value(state).unwrap();
    doc.as_object_mut().unwrap().remove("worker_events");
    serde_json::from_value::<BusState>(doc)
        .unwrap()
        .with_history(std::sync::Arc::clone(state.history()))
}

#[test]
fn unseen_archived_blocker_reaches_the_tui_and_feishu_once() {
    use crate::messaging::model::ARCHIVE_AFTER_MS;
    let (before, room, _, sender) = fixture();
    let mut after = before.clone();
    let alert = after
        .post_to_developer(
            room,
            sender,
            "[waiting-on-you] approve export".into(),
            vec![],
            1,
        )
        .unwrap();
    let now = ARCHIVE_AFTER_MS + 2;
    assert!(after.archive(now));
    assert!(after.has_notice(room, alert) && after.live_notices(room).next().is_none());

    let alerts = tui(&before, &after);
    after.prepare_feishu_alerts(&before, "session", "recipient", now);
    let count = after.feishu.outbox.len();
    let seen = after.clone();
    after.prepare_feishu_alerts(&seen, "session", "recipient", now + 1);
    assert_eq!((alerts.len(), count, after.feishu.outbox.len()), (1, 1, 1));
}

#[test]
fn restart_notice_keeps_covering_open_work_for_fifteen_minutes() {
    let (mut state, _, room, orch) = fixture();
    let worker = add_worker(&mut state, room, "worker");
    let id = send_to(
        &mut state,
        room,
        worker,
        Author::Agent(orch),
        "active before restart",
        1,
    );
    let notice = state
        .post_bus_notice(room, Some(orch), "Restarted old -> new".into(), 100)
        .unwrap();
    let restart_req = state.requests_for_message(notice).next().unwrap().id;
    state.finish_for_test(restart_req, "received", 101);
    let now = 100 + 11 * 60 * 1000;
    assert!(state.restart_covers(state.request(id).unwrap(), now));
    assert!(state.archive(now));
    assert!(state.live_requests().all(|r| r.id != restart_req));
    assert!(state.restart_covers(state.request(id).unwrap(), now));
    assert!(!state.restart_covers(state.request(id).unwrap(), 100 + 16 * 60 * 1000));
}

#[test]
fn upgrading_a_state_without_worker_events_recovers_a_retained_archived_failure() {
    use crate::messaging::model::ARCHIVE_AFTER_MS;
    let (mut state, _, work, orch) = fixture();
    let worker = add_worker(&mut state, work, "worker");
    let source = send_to(
        &mut state,
        work,
        worker,
        Author::Agent(orch),
        "check the build",
        1,
    );
    state
        .fail_missing_launch_directory(worker, "working directory missing".into(), 3)
        .unwrap();
    let at = ARCHIVE_AFTER_MS + 4;
    assert!(state.archive(at));
    let event = format!("ended:{}", source.0);
    assert!(
        state.worker_events.contains_key(&event) && state.live_requests().all(|r| r.id != source)
    );
    let mut restored = reload_without_worker_events(&state);
    restored.advance_routing_floor(at + 1);
    restored.retain_worker_outcomes(at + 1);
    assert!(restored.worker_events.contains_key(&event));
}

#[test]
fn steady_worker_reconciliation_is_bounded_after_interrupted_work_archives() {
    use crate::messaging::model::{Archived, History, PromptId, RequestId};
    fn elapsed(count: u64) -> std::time::Duration {
        let (mut state, _, room, _) = fixture();
        let worker = add_worker(&mut state, room, "worker");
        let id = send_to(&mut state, room, worker, Author::Developer, "prev", 1);
        state.recover_idle_request(id, 2).unwrap();
        let mut template = state.requests.remove(&id).unwrap();
        template.failure_reason = Some("interrupted".into());
        let mut history = History::default();
        for i in 0..count {
            template.id = RequestId(1001 + 2 * i);
            template.prompt.id = PromptId(1000 + 2 * i);
            template.prompt.submitted_at_ms = 1000 + i * 2;
            template.completed_at_ms = Some(1001 + i * 2);
            history.insert(Archived::Request(Box::new(template.clone())));
        }
        state.next_id = 1002 + count * 2;
        let mut state = state.with_history(std::sync::Arc::new(history));
        let now = 24 * 60 * 60 * 1000;
        state.advance_routing_floor(now);
        assert!(state.live_requests().next().is_none() && !state.retain_worker_outcomes(now));
        let start = std::time::Instant::now();
        for _ in 0..4 {
            assert!(!state.retain_worker_outcomes(now));
        }
        assert!(state.worker_events.is_empty());
        start.elapsed()
    }
    let (small, large) = (elapsed(500), elapsed(50_000));
    assert!(
        large <= small.max(std::time::Duration::from_millis(2)) * 4,
        "4 no-op reconciliations: 500={small:?}, 50000={large:?}"
    );
}

#[test]
fn legacy_backfill_keeps_the_archived_evidence_for_a_superseded_request() {
    use crate::messaging::model::ARCHIVE_AFTER_MS;
    let (mut state, _, room, _) = fixture();
    let worker = add_worker(&mut state, room, "worker");
    let first = send_to(&mut state, room, worker, Author::Developer, "first", 1);
    state.recover_idle_request(first, 2).unwrap();
    let second = send_to(
        &mut state,
        room,
        worker,
        Author::Developer,
        "replacement",
        180_000,
    );
    state.finish_for_test(second, "second answer", 185_000);
    let at = 190_000 + ARCHIVE_AFTER_MS;
    assert!(state.archive(at));
    let key = format!("ended:{}", first.0);
    let expected = state.worker_events[&key].text.clone();
    assert!(expected.contains("superseded"), "{expected}");
    assert!(state
        .live_requests()
        .all(|r| r.id != first && r.id != second));
    let mut reloaded = reload_without_worker_events(&state);
    reloaded.advance_routing_floor(at + 1);
    reloaded.retain_worker_outcomes(at + 1);
    assert_eq!(reloaded.worker_events[&key].text, expected);
}

#[test]
fn a_new_room_orchestrator_receives_a_retained_failure_while_other_outcomes_exist() {
    use crate::messaging::model::ARCHIVE_AFTER_MS;
    let (mut state, master, first_room, _) = fixture();
    let worker_a = add_worker(&mut state, first_room, "worker A");
    let pending_a = send_to(&mut state, first_room, worker_a, Author::Developer, "A", 2);
    state
        .fail_missing_launch_directory(worker_a, "missing".into(), 3)
        .unwrap();
    let room_b = state.create_room("second").unwrap();
    let worker_b = add_worker(&mut state, room_b, "worker B");
    let pending_b = send_to(&mut state, room_b, worker_b, Author::Developer, "B", 4);
    state
        .fail_missing_launch_directory(worker_b, "missing".into(), 5)
        .unwrap();
    let now = ARCHIVE_AFTER_MS + 10;
    assert!(state.archive(now));
    let key_b = format!("ended:{}", pending_b.0);
    assert!(state
        .worker_events
        .contains_key(&format!("ended:{}", pending_a.0)));
    assert!(!state.worker_events.contains_key(&key_b));
    assert!(state.live_requests().all(|r| r.id != pending_b));
    let orch_b = add_worker(&mut state, master, "second master");
    state.bind_orchestrator(orch_b, room_b).unwrap();
    state.retain_worker_outcomes(now + 1);
    assert!(state.worker_events.contains_key(&key_b));
}

#[test]
fn an_archived_failure_becomes_eligible_when_the_restart_grace_expires() {
    use crate::messaging::model::{
        AgentRuntimeIdentity, DeliveryEpoch, RequestPhase, ARCHIVE_AFTER_MS,
    };
    use crate::utils::restart_record::RestartLog;
    let reload = |s: &BusState| {
        serde_json::from_slice::<BusState>(&serde_json::to_vec(s).unwrap())
            .unwrap()
            .with_history(std::sync::Arc::clone(s.history()))
    };
    let announce = |s: &mut BusState, at: u64| {
        let rec = RestartLog {
            at_ms: at,
            who: "op".into(),
            old_sha: "a".into(),
            new_sha: "b".into(),
            old_binary: "/a".into(),
            new_binary: "/b".into(),
            outcome: "restarted".into(),
            reason: String::new(),
        };
        assert!(s.announce_restart(&rec, at).unwrap());
    };
    let finish_restart = |s: &mut BusState, at: u64| {
        let id = s
            .live_requests()
            .find(|r| {
                r.prompt.author == Author::Bus
                    && r.prompt.submitted_at_ms == at
                    && r.prompt.text.starts_with("Restarted ")
            })
            .unwrap()
            .id;
        s.finish_for_test(id, "received", at + 1);
    };
    let queued_failures = |s: &BusState, room: RoomId, orch: AgentId| -> Vec<String> {
        s.live_requests()
            .filter(|r| {
                r.room_id == room
                    && r.agent_id == orch
                    && r.phase == RequestPhase::Queued
                    && r.bus_generated
                    && r.prompt.text.contains("reply_not_captured")
            })
            .map(|r| r.prompt.text.clone())
            .collect()
    };

    let (mut state, _, room, orch) = fixture();
    let worker = add_worker(&mut state, room, "worker");
    state
        .set_agent_runtime_identity(
            worker,
            AgentRuntimeIdentity {
                launch_id: Some("worker-launch".into()),
                terminal_id: Some("terminal".into()),
                pane_id: Some("pane".into()),
                session_id: None,
            },
        )
        .unwrap();
    let source = send_to(&mut state, room, worker, Author::Agent(orch), "work", 1);
    state.begin_submission(source, "worker-launch", 0).unwrap();
    state
        .stamp_delivery_epoch(
            source,
            DeliveryEpoch {
                generation: 1,
                terminal_id: "terminal".into(),
                pane_id: "pane".into(),
            },
        )
        .unwrap();
    const GRACE: u64 = 15 * 60 * 1_000;
    let first_restart = 100;
    let key = format!("ended:{}", source.0);
    announce(&mut state, first_restart);
    finish_restart(&mut state, first_restart);
    assert_eq!(
        state.settle_generation_request(worker, source, 2, 102, |_| None),
        Some(source)
    );
    assert!(state.archive(first_restart + ARCHIVE_AFTER_MS + 60_000));
    assert!(state.live_requests().all(|r| r.id != source));
    assert!(!state.worker_events.contains_key(&key));

    // After first grace expires, continuing state matches reloaded control and queues 1 notice.
    let first_due = first_restart + GRACE + 1;
    let mut first_reload = reload(&state);
    first_reload.retain_worker_outcomes(first_due);
    state
        .route_worker_replies(first_due, &Default::default())
        .unwrap();
    assert_eq!(
        state.worker_events[&key].text,
        first_reload.worker_events[&key].text
    );
    let orig_notice = state.worker_events[&key].route.notification().unwrap();
    assert_eq!(queued_failures(&state, room, orch).len(), 1);

    // Second restart withdraws the undelivered queued copy; once its grace ends,
    // the continuing state must re-queue the same outcome as a cold reload.
    let second_restart = first_due + 100;
    let mut state = reload(&state);
    announce(&mut state, second_restart);
    assert!(state.retain_worker_outcomes(second_restart));
    assert!(
        !state.worker_events.contains_key(&key) && queued_failures(&state, room, orch).is_empty()
    );
    finish_restart(&mut state, second_restart);
    state.archive(second_restart + ARCHIVE_AFTER_MS + 60_000);
    let deadline = second_restart + GRACE;
    state
        .route_worker_replies(deadline, &Default::default())
        .unwrap();
    assert!(!state.worker_events.contains_key(&key));

    let mut cold = reload(&state);
    cold.route_worker_replies(deadline + 1, &Default::default())
        .unwrap();
    state
        .route_worker_replies(deadline + 1, &Default::default())
        .unwrap();
    assert_eq!(queued_failures(&cold, room, orch).len(), 1);
    assert_ne!(
        cold.worker_events[&key].route.notification(),
        Some(orig_notice)
    );
    assert_eq!(
        queued_failures(&state, room, orch),
        queued_failures(&cold, room, orch)
    );
}

#[test]
fn no_due_worker_outcome_is_bounded_with_fixed_pending_turns_during_restart_grace() {
    use crate::messaging::model::{
        scale_complexity_test::measure_us, Archived, History, PromptId, RequestId, SendMode,
        ARCHIVE_AFTER_MS,
    };
    const GROUPS: u64 = 100;
    const RESTART: u64 = 24 * 60 * 60 * 1_000;
    fn elapsed(count: u64) -> u64 {
        let (mut state, _, room, orch) = fixture();
        let worker = add_worker(&mut state, room, "worker");
        state
            .set_agent_runtime_identity(
                worker,
                crate::messaging::model::AgentRuntimeIdentity {
                    launch_id: Some("worker-launch".into()),
                    terminal_id: Some("t".into()),
                    pane_id: Some("p".into()),
                    session_id: None,
                },
            )
            .unwrap();
        let lead = send_to(&mut state, room, worker, Author::Developer, "run", 1);
        let member = send_to(&mut state, room, worker, Author::Developer, "more", 2);
        state.record_send_mode(&[lead], SendMode::Steer).unwrap();
        assert!(state.coalesce_queue(lead).is_some());
        state.begin_submission(lead, "worker-launch", 0).unwrap();
        assert!(state
            .close_turn_with_reason(lead, 4, "reply_not_captured".into())
            .unwrap());
        let lead_tpl = state.requests.remove(&lead).unwrap();
        let member_tpl = state.requests.remove(&member).unwrap();
        let restart = state
            .post_bus_notice(room, Some(orch), "Restarted a -> b".into(), RESTART)
            .unwrap();
        let note = state.requests_for_message(restart).next().unwrap().id;
        state.finish_for_test(note, "received", RESTART + 1);
        let warm_at = RESTART + ARCHIVE_AFTER_MS + 60_000;
        assert!(state.archive(warm_at));

        let per_group = count / GROUPS;
        let mut history: History = state.history().as_ref().clone();
        let mut expected = std::collections::BTreeSet::new();
        for g in 0..GROUPS {
            let first = RequestId(10_001 + g * per_group * 2);
            expected.insert(format!("ended:{}", first.0));
            for pos in 0..per_group {
                let mut row = if pos == 0 {
                    lead_tpl.clone()
                } else {
                    member_tpl.clone()
                };
                row.id = RequestId(first.0 + pos * 2);
                row.prompt.id = PromptId(row.id.0 - 1);
                row.group = (pos > 0).then_some(first);
                row.prompt.submitted_at_ms = 1_000 + g * 10_000 + pos;
                row.completed_at_ms = Some(7_000 + g * 10_000);
                history.insert(Archived::Request(Box::new(row)));
            }
        }
        state.next_id = 10_002 + count * 2;
        let mut restored = serde_json::from_slice::<BusState>(&serde_json::to_vec(&state).unwrap())
            .unwrap()
            .with_history(std::sync::Arc::new(history));
        assert!(!restored.retain_worker_outcomes(warm_at));
        let cost = measure_us(|| {
            for _ in 0..64 {
                assert!(!restored.retain_worker_outcomes(warm_at + 1));
            }
        });
        assert!(restored.worker_events.is_empty());
        assert!(restored.retain_worker_outcomes(RESTART + 15 * 60 * 1_000 + 1));
        assert_eq!(
            restored
                .worker_events
                .keys()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>(),
            expected
        );
        cost
    }
    let (small, large) = (elapsed(500), elapsed(50_000));
    assert!(
        large <= small.max(1_000) * 4,
        "64 pre-deadline reconciliations: 500={small}us, 50000={large}us"
    );
}
