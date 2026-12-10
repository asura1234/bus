use super::support::{test_prompt_content, test_request_payload};
use super::*;

#[test]
fn global_names_resume_preserves_legacy_sender_identity_without_a_snapshot() {
    assert_global_names_legacy_sender(None, None);
}

#[test]
fn global_names_resume_keeps_existing_sender_snapshot() {
    assert_global_names_legacy_sender(Some("captured-author"), None);
}

#[test]
fn global_names_resume_keeps_submitted_payload() {
    assert_global_names_legacy_sender(None, Some("already submitted payload"));
}

fn assert_global_names_legacy_sender(snapshot: Option<&str>, submitted: Option<&str>) {
    use crate::messaging::model::{Author, Draft};

    let (mut worker, first, _, dir, calls) = fixture(Provider::Codex, vec![]);
    let mut state = worker.state.clone();
    let room = state.create_room("legacy").unwrap();
    let author = state
        .create_agent(room, "second-author", Provider::Codex, dir.clone(), None)
        .unwrap();
    let recipient = state
        .create_agent(room, "recipient", Provider::Codex, dir.clone(), None)
        .unwrap();
    let request = state
        .submit_message_from(
            room,
            Draft {
                text: "legacy question".into(),
                files: vec![],
                recipient_ids: [recipient].into(),
            },
            Author::Agent(author),
            io::now_ms(),
        )
        .unwrap()[0];
    let mut document = serde_json::to_value(&state).unwrap();
    document["agents"][author.0.to_string()]["name"] = json!("author");
    if let Some(name) = snapshot {
        document["requests"][request.0.to_string()]["sender_identity"] = json!([name, room]);
    } else {
        document["requests"][request.0.to_string()]
            .as_object_mut()
            .unwrap()
            .remove("sender_identity");
    }
    document["requests"][request.0.to_string()]["submitted_payload"] = json!(submitted);
    worker
        .save(serde_json::from_value(document).unwrap())
        .unwrap();
    drop(worker);
    let mut worker = Worker::open(
        dir.clone(),
        Box::new(FakeTransport {
            replies: vec![].into(),
            calls,
            state_path: dir.join("state.json"),
        }),
    )
    .unwrap();
    assert_eq!(worker.state.agent(first).unwrap().name, "author");
    assert_eq!(
        worker.state.agent(author).unwrap().name,
        format!("author-{}", author.0)
    );
    assert_eq!(
        worker.state.request(request).unwrap().prompt.author,
        Author::Agent(author)
    );
    assert!(worker.state.queued_requests(recipient).contains(&request));
    assert_eq!(
        worker.state.request(request).unwrap().sender_identity,
        Some((snapshot.unwrap_or("author").into(), room))
    );
    // Current names are unique, but the old queued author's name may now
    // belong to the survivor. Preserve that historical name with its real ID.
    // Same-room payloads use the compact header; frozen payloads stay exact.
    let expected = submitted
        .map(str::to_owned)
        .unwrap_or_else(|| match snapshot {
            Some(name) => format!("{name} (agent {}):\nlegacy question", author.0),
            None => format!("author (agent {}):\nlegacy question", author.0),
        });
    let actual = worker.state.render_request_payload(request).unwrap();
    let actual = if submitted.is_some() {
        actual
    } else {
        test_request_payload(&mut worker.state, request).unwrap()
    };
    assert_eq!(
        actual, expected,
        "migration must preserve the historical sender name of a legacy queued message"
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn global_names_resume_repairs_duplicates_once_preserving_ids_binding_and_queue() {
    let (mut worker, first, _, dir, calls) = fixture(Provider::Codex, vec![]);
    let mut state = worker.state.clone();
    let side = state.create_room("side").unwrap();
    let second = state
        .create_agent(side, "second", Provider::Codex, dir.clone(), None)
        .unwrap();
    let reserved = format!("author-{}", second.0);
    let third = state
        .create_agent(side, &reserved, Provider::Codex, dir.clone(), None)
        .unwrap();
    let master = state.master_room().unwrap().id;
    let orchestrator = state
        .create_agent(master, "orch", Provider::ClaudeCode, dir.clone(), None)
        .unwrap();
    state.bind_orchestrator(orchestrator, side).unwrap();
    worker.save(state).unwrap();
    let request = queue(&mut worker, side, second, "retained work");
    let original_request = worker.state.request(request).unwrap().clone();
    let identity = worker.state.agent(first).unwrap().runtime_identity.clone();
    let mut document = serde_json::to_value(&worker.state).unwrap();
    for id in [second, orchestrator] {
        document["agents"][id.0.to_string()]["name"] = json!("author");
    }
    worker
        .save(serde_json::from_value(document).unwrap())
        .unwrap();
    drop(worker);
    let open = || {
        Worker::open(
            dir.clone(),
            Box::new(FakeTransport {
                replies: vec![].into(),
                calls: Arc::clone(&calls),
                state_path: dir.join("state.json"),
            }),
        )
        .unwrap()
    };
    let worker = open();
    assert_eq!(worker.state.agent(first).unwrap().name, "author");
    assert_eq!(
        worker.state.agent(second).unwrap().name,
        format!("{reserved}-2")
    );
    assert_eq!(worker.state.agent(third).unwrap().name, reserved);
    assert_eq!(
        worker.state.agent(orchestrator).unwrap().name,
        format!("author-{}", orchestrator.0)
    );
    assert_eq!(
        worker.state.agent(first).unwrap().runtime_identity,
        identity
    );
    assert_eq!(worker.state.orchestrator_of(side).unwrap().id, orchestrator);
    assert_eq!(worker.state.request(request).unwrap(), &original_request);
    assert!(worker.state.queued_requests(second).contains(&request));
    let notices: Vec<_> = worker
        .state
        .notices(side)
        .filter(|p| p.text.contains("Agent renamed"))
        .map(|p| p.text.clone())
        .collect();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains(&format!("{reserved}-2")));
    drop(worker);
    let worker = open();
    assert_eq!(
        worker.state.agent(second).unwrap().name,
        format!("{reserved}-2")
    );
    assert_eq!(
        worker
            .state
            .notices(side)
            .filter(|p| p.text.contains("Agent renamed"))
            .count(),
        1
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reply_capture_diagnostics_record_loaded_ownership_before_restart_observations() {
    let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
    let request = queue(&mut worker, room, agent, "PRIVATE_PROMPT");
    worker.submit_ready().unwrap();
    let before = worker.state.request(request).unwrap().clone();
    let queued = queue(&mut worker, room, agent, "PRIVATE_QUEUED");
    let transport = FakeTransport {
        replies: vec![].into(),
        calls,
        state_path: dir.join("state.json"),
    };
    drop(worker);
    let capture = crate::utils::logging::test_capture::Capture::default();
    capture.run(|| {
        let worker = Worker::open(dir.clone(), Box::new(transport)).unwrap();
        assert_eq!(worker.state.request(request).unwrap(), &before);
        let log = capture.text();
        let row = log
            .lines()
            .find(|line| line.contains("bus.resume.open_request"))
            .expect("startup must record the saved request before replacing status observations");
        assert!(row.contains(&format!("request_id={} ", request.0)), "{row}");
        assert!(row.contains("uncertain_outcome=true"), "{row}");
        assert!(
            !log.lines()
                .any(|line| line.contains("bus.resume.open_request")
                    && line.contains(&format!("request_id={} ", queued.0))),
            "{log}"
        );
        assert!(!log.contains("PRIVATE"), "{log}");
    });
    std::fs::remove_dir_all(dir).unwrap();
}

fn resumed_info(provider: Provider) -> schema::AgentInfo {
    let kind = crate::messaging::identity::provider_kind(provider).label();
    serde_json::from_value(json!({
        "terminal_id": "restored-terminal", "pane_id": "pane",
        "name": "bus-r1-a2", "agent": kind, "agent_status": "idle",
        "agent_session": {"source": crate::messaging::identity::managed_source(provider), "agent": kind, "kind": "id", "value": "session"},
        "workspace_id": "workspace", "tab_id": "tab", "focused": false,
        "interactive_ready": true, "revision": 1
    })).unwrap()
}

/// Native fault injection: the resumed CLI prints its rejection and exits,
/// leaving the pane's shell alive. No real provider or live Bus is contacted.
struct RejectedResume {
    input_error: Option<&'static str>,
}

impl Transport for RejectedResume {
    fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
        match method {
            Method::AgentList(_) | Method::AgentListWithDetectionContext(_) => Ok(ResponseResult::AgentList { agents: vec![serde_json::from_value(json!({
                "terminal_id":"terminal", "pane_id":"pane", "workspace_id":"w1", "tab_id":"t1", "focused":false, "revision":1, "agent_status":"unknown",
                "launch_input_error": self.input_error,
                "native_resume":{"name":"bus-r1-a2","agent":"claude","session_id":"session","command":"claude --resume session","error":"provider exited before startup confirmation"}
            })).unwrap()] }),
            Method::PaneGet(_) => Ok(ResponseResult::PaneInfo {
                pane: serde_json::from_value(json!({
                    "pane_id":"pane", "terminal_id":"terminal", "workspace_id":"w1",
                    "tab_id":"t1", "focused":false, "agent_status":"unknown", "revision":1,
                    "agent_process_exited":true
                }))
                .unwrap(),
            }),
            Method::PaneRead(_) => Ok(ResponseResult::PaneRead {
                read: serde_json::from_value(json!({
                    "pane_id":"pane", "workspace_id":"w1", "tab_id":"t1", "revision":1,
                    "source":"recent", "format":"text", "truncated":false,
                    "text":"No conversation found with session ID: session\nscratch% "
                }))
                .unwrap(),
            }),
            other => panic!("failed resume must preserve the shell and queued work: {other:?}"),
        }
    }
}

#[test]
fn native_resume_failure_reaches_durable_request_status_and_sender() {
    assert_native_resume_failure_projection(None);
}

#[test]
fn owned_native_resume_with_both_errors_preserves_matching_cause_and_detail() {
    assert_native_resume_failure_projection(Some("launch input rejected before Enter"));
}

fn assert_native_resume_failure_projection(input_error: Option<&'static str>) {
    let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
    let mut state = worker.state.clone();
    let master = state.master_room().unwrap().id;
    let sender = state
        .create_agent(master, "sender", Provider::Codex, dir.clone(), None)
        .unwrap();
    state.bind_orchestrator(sender, room).unwrap();
    let request = state
        .submit_message_with(
            room,
            Draft {
                text: "retained task".into(),
                files: vec![],
                recipient_ids: [agent].into(),
            },
            Author::Agent(sender),
            io::now_ms(),
            true,
        )
        .unwrap()[0];
    worker.save(state).unwrap();
    let identity = worker.state.agent(agent).unwrap().runtime_identity.clone();
    drop(worker);
    let mut worker = Worker::open(dir.clone(), Box::new(RejectedResume { input_error })).unwrap();
    let infos = worker.poll().unwrap().unwrap();
    worker
        .cleanup_failed_startups(&infos, &mpsc::channel().0, io::now_ms())
        .unwrap();
    let failed = worker.state.agent(agent).unwrap();
    let error = failed
        .actionable_error
        .as_deref()
        .expect("restart must monitor resume startup");
    let screen_evidence = if input_error.is_some() {
        "Conversation screen omitted"
    } else {
        "No conversation found with session ID: session"
    };
    assert!(error.contains(screen_evidence), "{error}");
    assert!(error.contains("resume"), "{error}");
    assert_eq!(failed.status, RuntimeStatus::Unavailable);
    assert_eq!(failed.runtime_identity, identity);
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Abandoned
    );
    let closed = worker.state.request(request).unwrap();
    assert_eq!(
        closed.failure_reason.as_deref(),
        Some("native_resume_failed")
    );
    let detail = closed.submission_error.clone().unwrap();
    let message = closed.prompt.id;
    assert!(
        detail.contains("[native_resume_failed] provider exited before startup confirmation"),
        "{detail}"
    );
    assert!(detail.contains("Resend"), "{detail}");
    if let Some(input) = input_error {
        assert!(!detail.contains(input), "{detail}");
    } else {
        assert!(detail.contains("recreate"), "{detail}");
    }
    assert_eq!(
        worker
            .state
            .current_launch_attempt(agent)
            .unwrap()
            .cause
            .as_deref(),
        Some("native_resume_failed")
    );
    assert_eq!(closed.prompt.text, "retained task");
    assert!(closed.submission_boundary.is_none());
    assert!(failed.startup.as_ref().unwrap().reported);
    drop(worker);
    let mut worker = Worker::open(dir.clone(), Box::new(RejectedResume { input_error })).unwrap();
    assert!(
        worker
            .state
            .agent(agent)
            .unwrap()
            .startup
            .as_ref()
            .unwrap()
            .reported
    );
    assert!(worker
        .state
        .agent(agent)
        .unwrap()
        .actionable_error
        .is_some());
    let closed = worker.state.request(request).unwrap();
    assert_eq!(closed.phase, RequestPhase::Abandoned);
    assert_eq!(
        closed.failure_reason.as_deref(),
        Some("native_resume_failed")
    );
    assert_eq!(closed.submission_error.as_deref(), Some(detail.as_str()));
    let status = worker.control_message_at(message, io::now_ms()).unwrap();
    assert_eq!(status["requests"][0]["reason"], "native_resume_failed");
    assert_eq!(status["requests"][0]["detail"], detail);
    worker.state.retain_worker_outcomes(io::now_ms());
    let events = worker
        .state
        .worker_events_for(worker.state.request(request).unwrap());
    assert!(
        events
            .iter()
            .any(|(_, text)| text.contains("native_resume_failed") && text.contains("Resend")),
        "{events:?}"
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn missing_pane_after_restart_is_cleared_but_transport_failure_is_not_evidence() {
    struct MissingPane {
        code: &'static str,
        rejected: bool,
    }
    impl Transport for MissingPane {
        fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
            match method {
                Method::AgentList(_) | Method::AgentListWithDetectionContext(_) => {
                    Ok(ResponseResult::AgentList { agents: vec![] })
                }
                Method::PaneGet(_) => Err(TransportError {
                    timestamps: Default::default(),
                    code: Some(self.code.into()),
                    message: self.code.into(),
                    definitely_rejected: self.rejected,
                }),
                other => panic!("unexpected operation: {other:?}"),
            }
        }
    }
    // The transport's submission rejection bit is false for PaneGet's
    // pane_not_found response; it describes PTY input, not read evidence.
    for (code, rejected, cleared) in [
        ("pane_not_found", false, true),
        ("pane_not_found", true, true),
        ("timeout", false, false),
    ] {
        let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
        let request = worker
            .state
            .submit_message_with(
                room,
                Draft {
                    text: "retained after pane loss".into(),
                    files: vec![],
                    recipient_ids: [agent].into(),
                },
                Author::Developer,
                io::now_ms(),
                true,
            )
            .unwrap()[0];
        worker.transport = Box::new(MissingPane { code, rejected });
        worker.poll().unwrap();
        let observed = worker.state.agent(agent).unwrap();
        assert_eq!(
            observed.runtime_identity.pane_id.is_none(),
            cleared,
            "{code}"
        );
        assert_eq!(
            observed.runtime_identity.terminal_id.as_deref(),
            Some("terminal")
        );
        assert_eq!(
            observed.runtime_identity.session_id.as_deref(),
            Some("session")
        );
        if cleared {
            assert!(observed.actionable_error.is_some());
        }
        let message = worker.state.request(request).unwrap().prompt.id;
        let status = worker.control_message_at(message, io::now_ms()).unwrap();
        assert_eq!(status["requests"][0]["delivery_error"].is_string(), cleared);
        assert_eq!(
            worker.state.request(request).unwrap().phase,
            RequestPhase::Queued
        );
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cold_resume_rebinds_same_conversation_and_persists_new_terminal_for_each_provider() {
    // Bus restores the same provider conversation in a newly allocated PTY.
    // Requiring the old PTY ID incorrectly makes the restored agent unavailable.
    for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Cursor] {
        let (mut worker, agent, _room, dir, _calls) = fixture(
            provider,
            vec![Ok(ResponseResult::AgentList {
                agents: vec![resumed_info(provider)],
            })],
        );
        worker.poll().unwrap();
        let restored = worker.state.agent(agent).unwrap();
        assert_eq!(restored.status, RuntimeStatus::Idle, "{provider:?}");
        assert_eq!(
            restored.runtime_identity.terminal_id.as_deref(),
            Some("restored-terminal")
        );
        assert_eq!(
            restored.runtime_identity.session_id.as_deref(),
            Some("session")
        );
        assert_eq!(
            restored.runtime_identity.launch_id.as_deref(),
            Some("launch")
        );
        assert!(restored.hook_setup_confirmed);
        let saved = JsonStore::new(dir.join("state.json"))
            .load()
            .unwrap()
            .unwrap();
        assert_eq!(
            saved.agent(agent).unwrap().runtime_identity,
            restored.runtime_identity
        );
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cold_resume_rebinds_unstarted_codex_and_delivers_its_first_prompt_once() {
    let mut info = resumed_info(Provider::Codex);
    info.agent_session = None;
    let (mut worker, agent, room, dir, calls) = fixture(
        Provider::Codex,
        vec![
            Ok(ResponseResult::AgentList {
                agents: vec![info.clone()],
            }),
            Ok(ResponseResult::AgentInfo { agent: info }),
            Ok(ResponseResult::Ok {}),
        ],
    );
    let mut state = worker.state.clone();
    let mut identity = state.agent(agent).unwrap().runtime_identity.clone();
    identity.session_id = None;
    state.set_agent_runtime_identity(agent, identity).unwrap();
    worker.save(state).unwrap();
    let request = queue(&mut worker, room, agent, "first prompt after restart");
    worker.poll().unwrap();
    let restored = worker.state.agent(agent).unwrap();
    assert_eq!(restored.status, RuntimeStatus::Idle);
    assert_eq!(
        restored.runtime_identity.terminal_id.as_deref(),
        Some("restored-terminal")
    );
    assert!(restored.runtime_identity.session_id.is_none());
    worker.submit_ready().unwrap();
    worker.submit_ready().unwrap();
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Submitting
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|method| **method == "agent.prompt_if_unbound_at_generation")
            .count(),
        1
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cold_resume_after_startup_failure_accepts_explicitly_resent_work() {
    let mut info = resumed_info(Provider::Codex);
    info.agent_session = None;
    let (mut worker, agent, room, dir, calls) = fixture(
        Provider::Codex,
        vec![
            Ok(ResponseResult::AgentList {
                agents: vec![info.clone()],
            }),
            Ok(ResponseResult::AgentInfo {
                agent: info.clone(),
            }),
            Ok(ResponseResult::Ok {}),
        ],
    );
    let mut state = worker.state.clone();
    let mut identity = state.agent(agent).unwrap().runtime_identity.clone();
    identity.session_id = None;
    state.set_agent_runtime_identity(agent, identity).unwrap();
    worker.save(state).unwrap();
    let closed = queue(&mut worker, room, agent, "never submitted before failure");
    let mut state = worker.state.clone();
    state
        .set_agent_startup(
            agent,
            Some(crate::messaging::model::AgentStartup {
                command: "codex".into(),
                started_at_ms: io::now_ms(),
                reported: true,
                process_observed: false,
                native_terminal_id: None,
                recovery: None,
                failure: Some(crate::messaging::model::StartupFailure {
                    cause: None,
                    reason: "provider launch ended before startup was confirmed".into(),
                    recovery: "Repair startup. Resend the closed work.".into(),
                }),
            }),
        )
        .unwrap();
    state.abandon_failed_startup_queue(agent, io::now_ms());
    worker.save(state).unwrap();
    assert_eq!(
        worker.state.request(closed).unwrap().phase,
        RequestPhase::Abandoned
    );
    worker.poll().unwrap();
    let restored = worker.state.agent(agent).unwrap();
    assert_eq!(restored.status, RuntimeStatus::Idle);
    assert_eq!(
        restored.runtime_identity.terminal_id.as_deref(),
        Some("restored-terminal")
    );
    worker
        .cleanup_failed_startups(&[info], &mpsc::channel().0, io::now_ms())
        .unwrap();
    assert!(worker.state.agent(agent).unwrap().startup.is_none());
    let resent = queue(&mut worker, room, agent, "explicit resend after recovery");
    worker.submit_ready().unwrap();
    worker.submit_ready().unwrap();
    assert_eq!(
        worker.state.request(resent).unwrap().phase,
        RequestPhase::Submitting
    );
    assert_eq!(
        worker.state.request(closed).unwrap().phase,
        RequestPhase::Abandoned
    );
    assert_eq!(
        worker
            .state
            .request(closed)
            .unwrap()
            .failure_reason
            .as_deref(),
        Some("agent_startup_failed")
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|method| **method == "agent.prompt_if_unbound_at_generation")
            .count(),
        1
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cold_resume_rejects_foreign_missing_and_ambiguous_ownership() {
    for case in [
        "name",
        "provider",
        "session",
        "source",
        "kind",
        "missing-session",
        "ambiguous",
        "other-owner",
        "invalidated",
        "unbound",
    ] {
        let mut info = resumed_info(Provider::Codex);
        match case {
            "name" => info.name = Some("other-agent".into()),
            "provider" => info.agent = Some("claude".into()),
            "session" => info.agent_session.as_mut().unwrap().value = "foreign".into(),
            "source" => info.agent_session.as_mut().unwrap().source = "untrusted".into(),
            "kind" => info.agent_session.as_mut().unwrap().kind = schema::AgentSessionRefKind::Path,
            "missing-session" => info.agent_session = None,
            _ => {}
        }
        let mut infos = vec![info];
        if case == "ambiguous" {
            let mut other = infos[0].clone();
            other.terminal_id = "duplicate".into();
            other.pane_id = "duplicate-pane".into();
            infos.push(other);
        }
        let (mut worker, agent, room, dir, calls) = fixture(
            Provider::Codex,
            vec![Ok(ResponseResult::AgentList { agents: infos })],
        );
        let mut state = worker.state.clone();
        match case {
            "other-owner" => {
                let other = state
                    .create_agent(room, "other", Provider::Codex, dir.clone(), None)
                    .unwrap();
                state
                    .set_agent_runtime_identity(
                        other,
                        AgentRuntimeIdentity {
                            terminal_id: Some("restored-terminal".into()),
                            ..Default::default()
                        },
                    )
                    .unwrap();
            }
            "invalidated" => state.invalidate_agent_session(agent).unwrap(),
            "unbound" => {
                let mut identity = state.agent(agent).unwrap().runtime_identity.clone();
                identity.session_id = None;
                state.set_agent_runtime_identity(agent, identity).unwrap();
            }
            _ => {}
        }
        worker.save(state).unwrap();
        queue(&mut worker, room, agent, "must not deliver");
        worker.poll().unwrap();
        worker.submit_ready().unwrap();
        assert_eq!(
            worker.state.agent(agent).unwrap().status,
            RuntimeStatus::Unavailable,
            "{case}"
        );
        assert_eq!(
            worker
                .state
                .agent(agent)
                .unwrap()
                .runtime_identity
                .terminal_id
                .as_deref(),
            Some("terminal"),
            "{case}"
        );
        assert_eq!(
            *calls.lock().unwrap(),
            vec!["agent.list_with_detection_context", "pane.get"],
            "{case}"
        );
        assert_eq!(
            worker
                .state
                .notices(worker.state.master_room().unwrap().id)
                .count(),
            0,
            "unknown exit evidence must not notify: {case}"
        );
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cold_resume_preserves_uncertain_request_and_settles_its_original_reply_once() {
    let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
    let request = queue(&mut worker, room, agent, "original instruction");
    worker.submit_ready().unwrap(); // Its transport outcome is unknown: never send twice.
    let queued = queue(&mut worker, room, agent, "next instruction");
    let before = worker.state.request(request).unwrap().clone();
    let transport = FakeTransport {
        replies: vec![Ok(ResponseResult::AgentList {
            agents: vec![resumed_info(Provider::Codex)],
        })]
        .into(),
        calls: Arc::clone(&calls),
        state_path: dir.join("state.json"),
    };
    drop(worker);
    let mut worker = Worker::open(dir.clone(), Box::new(transport)).unwrap();
    worker.poll().unwrap();
    worker.submit_ready().unwrap();
    assert_eq!(worker.state.request(request).unwrap(), &before);
    assert_eq!(
        worker.state.request(queued).unwrap().phase,
        RequestPhase::Queued
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|m| **m == "agent.prompt_if_idle_at_generation")
            .count(),
        1
    );
    record(
        &dir,
        Provider::Codex,
        json!({"hook_event_name":"UserPromptSubmit","session_id":"session","turn_id":"original-turn","prompt":"original instruction"}),
    );
    record(
        &dir,
        Provider::Codex,
        json!({"hook_event_name":"Stop","session_id":"session","turn_id":"original-turn","last_assistant_message":"original reply after restart"}),
    );
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    // Repeated callbacks/polls cannot attach this final to the next request.
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    let settled = worker.state.request(request).unwrap();
    assert_eq!(settled.phase, RequestPhase::Completed);
    assert!(
        settled
            .reply()
            .is_some_and(|reply| !reply.text.trim().is_empty()),
        "{settled:?}"
    );
    assert!(settled.failure_reason.is_none());
    assert!(!worker
        .state
        .room(room)
        .unwrap()
        .latest_replies
        .contains_key(&agent));
    assert_eq!(
        worker.state.request(queued).unwrap().phase,
        RequestPhase::Queued
    );
    assert!(worker.state.request(queued).unwrap().reply().is_none());
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn interactive_ready_releases_setup_gate_but_pending_deletion_stays_closed() {
    for deleting in [false, true] {
        let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
        let request = queue(&mut worker, room, agent, "original");
        worker.submit_ready().unwrap();
        let mut state = worker.state.clone();
        state
            .observe_status(agent, RuntimeStatus::Working, 3)
            .unwrap();
        worker.save(state).unwrap();
        record(
            &dir,
            Provider::Codex,
            json!({"hook_event_name":"UserPromptSubmit","session_id":"session","turn_id":"turn","prompt":"original"}),
        );
        record(
            &dir,
            Provider::Codex,
            json!({"hook_event_name":"Stop","session_id":"session","turn_id":"turn","last_assistant_message":"pending final"}),
        );
        worker
            .consume_callbacks(agent, &dir.join("callbacks/launch"))
            .unwrap();
        let mut value = serde_json::to_value(&worker.state).unwrap();
        value["agents"][agent.0.to_string()]["hook_setup_confirmed"] = json!(false);
        value["agents"][agent.0.to_string()]["deletion_pending"] = json!(deleting);
        value["agents"][agent.0.to_string()]["actionable_error"] =
            json!("keep setup or deletion warning");
        worker.save(serde_json::from_value(value).unwrap()).unwrap();
        worker.transport = Box::new(FakeTransport {
            replies: vec![Ok(ResponseResult::AgentList {
                agents: vec![resumed_info(Provider::Codex)],
            })]
            .into(),
            calls: Arc::clone(&calls),
            state_path: dir.join("state.json"),
        });
        worker.poll().unwrap();
        let restored = worker.state.agent(agent).unwrap();
        assert_eq!(restored.hook_setup_confirmed, !deleting);
        assert_eq!(restored.deletion_pending, deleting);
        assert_eq!(
            restored.runtime_identity.terminal_id.as_deref(),
            Some("restored-terminal")
        );
        if deleting {
            assert_eq!(restored.status, RuntimeStatus::Unavailable);
            assert_eq!(
                restored.actionable_error.as_deref(),
                Some("keep setup or deletion warning")
            );
            let settled = worker.state.request(request).unwrap();
            assert_eq!(settled.phase, RequestPhase::Completed);
            assert!(
                settled
                    .reply()
                    .is_some_and(|reply| !reply.text.trim().is_empty()),
                "{settled:?}"
            );
            assert!(settled.failure_reason.is_none());
            assert!(!worker
                .state
                .room(room)
                .unwrap()
                .latest_replies
                .contains_key(&agent));
        } else {
            assert_eq!(restored.status, RuntimeStatus::Idle);
            assert!(restored.actionable_error.is_none());
        }
        worker.submit_ready().unwrap();
        assert_eq!(
            calls
                .lock()
                .unwrap()
                .iter()
                .filter(|m| **m == "agent.prompt_if_idle_at_generation")
                .count(),
            1
        );
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

struct ResumeDeliveryTransport {
    info: schema::AgentInfo,
    submitted: Arc<Mutex<Vec<serde_json::Value>>>,
    state_path: PathBuf,
}

impl Transport for ResumeDeliveryTransport {
    fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
        match method {
            Method::AgentList(_) | Method::AgentListWithDetectionContext(_) => {
                Ok(ResponseResult::AgentList {
                    agents: vec![self.info.clone()],
                })
            }
            Method::AgentPromptIfIdle(params) | Method::AgentPromptIfIdleAtGeneration(params) => {
                let saved = JsonStore::new(self.state_path.clone())
                    .load()
                    .unwrap()
                    .unwrap();
                let agent = saved.agents().next().unwrap();
                assert_eq!(
                    agent.runtime_identity.terminal_id.as_deref(),
                    Some(params.expected_terminal_id.as_str())
                );
                assert_eq!(
                    saved.requests().next().unwrap().phase,
                    RequestPhase::Submitting
                );
                self.submitted
                    .lock()
                    .unwrap()
                    .push(serde_json::to_value(params).unwrap());
                // Unknown acknowledgement: preserve uncertainty instead of retrying.
                Ok(ResponseResult::Ok {})
            }
            _ => panic!("unexpected restore transport call: {method:?}"),
        }
    }
}

#[test]
fn cold_resume_delivers_queued_prompt_once_using_the_durably_rebound_identity() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::Codex, vec![]);
    let request = queue(&mut worker, room, agent, "only once after resume");
    let submitted = Arc::new(Mutex::new(Vec::new()));
    worker.transport = Box::new(ResumeDeliveryTransport {
        info: resumed_info(Provider::Codex),
        submitted: Arc::clone(&submitted),
        state_path: dir.join("state.json"),
    });
    worker.tick().unwrap();
    worker.tick().unwrap();
    let calls = submitted.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0]["target"], "pane");
    assert_eq!(calls[0]["expected_terminal_id"], "restored-terminal");
    assert_eq!(calls[0]["expected_session_id"], "session");
    assert_eq!(
        test_prompt_content(calls[0]["text"].as_str().unwrap()),
        "only once after resume"
    );
    assert!(worker.state.request(request).unwrap().uncertain_outcome);
    drop(calls);
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cold_resume_save_failure_cannot_deliver_or_adopt_an_unpersisted_identity() {
    let (mut worker, agent, room, dir, calls) = fixture(
        Provider::Codex,
        vec![Ok(ResponseResult::AgentList {
            agents: vec![resumed_info(Provider::Codex)],
        })],
    );
    let request = queue(&mut worker, room, agent, "must wait for durable identity");
    std::fs::rename(dir.join("state.json"), dir.join("saved-state.json")).unwrap();
    std::fs::create_dir(dir.join("state.json")).unwrap();
    assert!(worker.tick().is_err());
    assert_eq!(
        worker
            .state
            .agent(agent)
            .unwrap()
            .runtime_identity
            .terminal_id
            .as_deref(),
        Some("terminal")
    );
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Queued
    );
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["agent.list_with_detection_context"]
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn upgraded_agents_keep_saved_instructions_and_pending_work_without_new_turns() {
    for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Cursor] {
        for role in ["worker", "default-orchestrator", "custom-orchestrator"] {
            let (mut worker, original, room, dir, calls) = fixture(provider, vec![]);
            let agent = if role == "worker" {
                original
            } else {
                let master = worker.state.master_room().unwrap().id;
                let id = worker
                    .state
                    .create_agent(master, role, provider, dir.clone(), None)
                    .unwrap();
                worker.state.bind_orchestrator(id, room).unwrap();
                worker
                    .state
                    .set_agent_runtime_identity(
                        id,
                        AgentRuntimeIdentity {
                            launch_id: Some("legacy".into()),
                            terminal_id: Some("orchestrator-terminal".into()),
                            pane_id: Some("orchestrator-pane".into()),
                            session_id: Some("orchestrator-session".into()),
                        },
                    )
                    .unwrap();
                id
            };
            let home = worker.state.agent(agent).unwrap().room_id;
            let active = if role == "worker" {
                let id = queue(&mut worker, home, agent, "already in flight");
                worker.state.begin_submission(id, "launch", 0).unwrap();
                Some((id, worker.state.request(id).unwrap().clone()))
            } else {
                None
            };
            let queued = queue(&mut worker, home, agent, "work waiting before upgrade");
            let launch = worker
                .state
                .agent(agent)
                .unwrap()
                .runtime_identity
                .launch_id
                .as_ref()
                .unwrap();
            let spool = dir.join("callbacks").join(launch);
            std::fs::create_dir_all(&spool).unwrap();
            let prompt = spool.join("system-prompt.md");
            if role != "worker" {
                std::fs::write(&prompt, format!("old {role} instructions")).unwrap();
            }
            let old_prompt = std::fs::read(&prompt).ok();
            // A pre-upgrade state has no knowledge of the new messaging rules.
            let mut document = serde_json::to_value(&worker.state).unwrap();
            document["agents"][agent.0.to_string()]
                .as_object_mut()
                .unwrap()
                .remove("messaging_rules_version");
            let legacy = serde_json::from_value(document).unwrap();
            worker.store.save(&legacy).unwrap();
            drop(worker);
            let transport = || FakeTransport {
                replies: VecDeque::new(),
                calls: Arc::clone(&calls),
                state_path: dir.join("state.json"),
            };
            let resumed = Worker::open(dir.clone(), Box::new(transport())).unwrap();
            if let Some((id, before)) = &active {
                assert_eq!(
                    resumed.state.agent(agent).unwrap().current_request,
                    Some(*id)
                );
                assert_eq!(
                    resumed.state.request(*id).unwrap(),
                    before,
                    "upgrade must preserve active ownership"
                );
            }
            let pending = resumed.state.queued_requests(agent).to_vec();
            assert_eq!(
                pending,
                vec![queued],
                "upgrade must not prepend a rules-refresh task: {provider:?}/{role}"
            );
            assert_eq!(
                std::fs::read(&prompt).ok(),
                old_prompt,
                "custom/saved prompt must survive"
            );
            drop(resumed);
            let again = Worker::open(dir.clone(), Box::new(transport())).unwrap();
            assert_eq!(
                again.state.queued_requests(agent),
                pending,
                "restart must not enqueue twice"
            );
            drop(again);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn cold_resume_after_failed_startup_reopens_without_replaying_closed_work() {
    let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
    let mut state = worker.state.clone();
    let mut identity = state.agent(agent).unwrap().runtime_identity.clone();
    identity.session_id = None;
    state.set_agent_runtime_identity(agent, identity).unwrap();
    worker.save(state).unwrap();
    let closed = queue(&mut worker, room, agent, "closed work must not replay");
    worker
        .watch_agent_startup(agent, vec!["codex".into()])
        .unwrap();
    worker
        .cleanup_failed_startups(&[], &mpsc::channel().0, u64::MAX)
        .unwrap();
    let closed_before = worker.state.request(closed).unwrap().clone();
    assert_eq!(closed_before.phase, RequestPhase::Abandoned);
    drop(worker);
    let mut info = resumed_info(Provider::Codex);
    info.agent_session = None;
    let mut worker = Worker::open(
        dir.clone(),
        Box::new(FakeTransport {
            replies: vec![
                Ok(ResponseResult::AgentList {
                    agents: vec![info.clone()],
                }),
                Ok(ResponseResult::AgentInfo {
                    agent: info.clone(),
                }),
                Ok(ResponseResult::Ok {}),
            ]
            .into(),
            calls: Arc::clone(&calls),
            state_path: dir.join("state.json"),
        }),
    )
    .unwrap();
    let infos = worker.poll().unwrap().unwrap();
    worker
        .cleanup_failed_startups(&infos, &mpsc::channel().0, io::now_ms())
        .unwrap();
    assert_eq!(
        worker
            .state
            .agent(agent)
            .unwrap()
            .runtime_identity
            .terminal_id
            .as_deref(),
        Some("restored-terminal")
    );
    assert!(worker.state.agent(agent).unwrap().startup.is_none());
    let resent = queue(
        &mut worker,
        room,
        agent,
        "explicit resend after cold startup recovery",
    );
    worker.submit_ready().unwrap();
    worker.submit_ready().unwrap();
    assert_eq!(worker.state.request(closed).unwrap(), &closed_before);
    assert_eq!(
        worker.state.request(resent).unwrap().phase,
        RequestPhase::Submitting
    );
    assert_eq!(
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|method| **method == "agent.prompt_if_unbound_at_generation")
            .count(),
        1
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn startup_timeout_sessionless_resume_rebinds_every_provider() {
    for provider in [
        Provider::ClaudeCode,
        Provider::Codex,
        Provider::Cursor,
        Provider::Grok,
        Provider::Kimi,
    ] {
        let mut info = resumed_info(provider);
        info.agent_session = None;
        let (mut worker, agent, room, dir, calls) = fixture(
            provider,
            vec![
                Ok(ResponseResult::AgentList {
                    agents: vec![info.clone()],
                }),
                Ok(ResponseResult::AgentInfo { agent: info }),
                Ok(ResponseResult::Ok {}),
            ],
        );
        let mut state = worker.state.clone();
        let mut identity = state.agent(agent).unwrap().runtime_identity.clone();
        identity.session_id = None;
        state.set_agent_runtime_identity(agent, identity).unwrap();
        worker.save(state).unwrap();
        let request = queue(&mut worker, room, agent, "first prompt after restart");
        worker.poll().unwrap();
        let restored = worker.state.agent(agent).unwrap();
        assert_eq!(restored.status, RuntimeStatus::Idle);
        assert_eq!(
            restored.runtime_identity.terminal_id.as_deref(),
            Some("restored-terminal")
        );
        assert!(restored.runtime_identity.session_id.is_none());
        worker.submit_ready().unwrap();
        worker.submit_ready().unwrap();
        assert_eq!(
            worker.state.request(request).unwrap().phase,
            if matches!(provider, Provider::Codex | Provider::Kimi) {
                RequestPhase::Submitting
            } else {
                RequestPhase::Queued
            },
            "{provider:?}: providers with startup hooks still need that session before delivery"
        );
        assert_eq!(
            calls
                .lock()
                .unwrap()
                .iter()
                .filter(|method| **method == "agent.prompt_if_unbound_at_generation")
                .count(),
            usize::from(matches!(provider, Provider::Codex | Provider::Kimi))
        );
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn cold_resume_delivers_role_to_new_agy_conversation_after_bootstrap_attempt() {
    check_agy_cold_restore(false);
}

#[test]
fn restored_agy_does_not_bind_an_unconsumed_session_start_from_the_retired_terminal() {
    check_agy_cold_restore(true);
}

fn check_agy_cold_restore(pending_prior_start: bool) {
    use crate::agents::providers::agy;
    use crate::messaging::coordinator::resume::{
        for_native_resume, unstarted_plan, NativeResumeContext, NativeResumeFacts,
    };

    const PRIOR_SESSION: &str = "22222222-1234-4567-89ab-222222222222";
    const REPLACEMENT_SHELL_PID: u32 = 42202;

    struct RecordingTerminal {
        native: crate::terminal::TerminalState,
        observe_session_reports: bool,
        info: schema::AgentInfo,
        inputs: Arc<Mutex<Vec<(String, String)>>>,
    }
    impl Transport for RecordingTerminal {
        fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
            match method {
                Method::AgentList(_) | Method::AgentListWithDetectionContext(_) => {
                    Ok(ResponseResult::AgentList {
                        agents: vec![self.info.clone()],
                    })
                }
                Method::AgentGet(_) => Ok(ResponseResult::AgentInfo {
                    agent: self.info.clone(),
                }),
                Method::AgentPromptIfUnboundAtGeneration(params) => {
                    assert_eq!(params.expected_terminal_id, self.info.terminal_id);
                    assert_eq!(Some(&params.expected_managed_name), self.info.name.as_ref());
                    self.inputs
                        .lock()
                        .unwrap()
                        .push((params.expected_terminal_id, params.text));
                    Ok(ResponseResult::AgentPrompted {
                        agent: self.info.clone(),
                        timestamps: Default::default(),
                        discarded_aborted_payload: false,
                    })
                }
                Method::PaneReportAgentSession(params) if self.observe_session_reports => {
                    assert_eq!(params.pane_id, self.info.pane_id);
                    // The retired hook cannot name the replacement shell in its ancestry.
                    assert!(!params.reporter.is_empty());
                    assert!(params
                        .reporter
                        .iter()
                        .all(|p| p.pid != REPLACEMENT_SHELL_PID));
                    let session = crate::agents::resume::catalog::session_ref_from_report(
                        &params.source,
                        &params.agent,
                        params.agent_session_id,
                        params.agent_session_path,
                    );
                    self.native.set_agent_session_ref_for_session_start(
                        params.source,
                        params.agent,
                        session,
                        params.seq,
                        params.session_start_source,
                        &[],
                    );
                    self.info.agent_session =
                        self.native.persisted_agent_session.as_ref().map(|s| {
                            schema::AgentSessionInfo {
                                source: s.source.clone(),
                                agent: s.agent.clone(),
                                kind: schema::AgentSessionRefKind::Id,
                                value: s.session_ref.value.clone(),
                            }
                        });
                    Ok(ResponseResult::Ok {})
                }
                Method::AgentPromptIfIdleAtGeneration(params) if self.observe_session_reports => {
                    assert_eq!(params.expected_terminal_id, self.info.terminal_id);
                    assert_eq!(params.expected_pane_id, self.info.pane_id);
                    assert_eq!(params.expected_generation, Some(self.info.generation));
                    assert_eq!(
                        Some(params.expected_agent.as_str()),
                        self.info.agent.as_deref()
                    );
                    assert_eq!(
                        Some(params.expected_session_id.as_str()),
                        self.info.agent_session.as_ref().map(|s| s.value.as_str()),
                    );
                    self.inputs
                        .lock()
                        .unwrap()
                        .push((params.expected_terminal_id, params.text));
                    Ok(ResponseResult::AgentPrompted {
                        agent: self.info.clone(),
                        timestamps: Default::default(),
                        discarded_aborted_payload: false,
                    })
                }
                _ => Ok(ResponseResult::Ok {}),
            }
        }
    }

    let _providers = provider_binaries();
    let root = crate::utils::test_temp::unique_temp_path("agy-role-restore");
    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut state = BusState::new();
    let work_room = state.create_room("team").unwrap();
    let master = state.ensure_master_room();
    let id = state
        .create_agent(master, "lead", Provider::Agy, project.clone(), None)
        .unwrap();
    state.bind_orchestrator(id, work_room).unwrap();
    let name = crate::messaging::identity::managed_name(master, id);
    let launch = "agy-role";
    let mut original = resumed_info(Provider::Agy);
    original.name = Some(name.clone());
    original.terminal_id = "first-terminal".into();
    original.generation = 1;
    original.agent_session = None;
    original.native_ready = true;
    state
        .set_agent_runtime_identity(
            id,
            AgentRuntimeIdentity {
                launch_id: Some(launch.into()),
                terminal_id: Some(original.terminal_id.clone()),
                pane_id: Some(original.pane_id.clone()),
                session_id: None,
            },
        )
        .unwrap();
    state.confirm_hook_setup(id).unwrap();
    JsonStore::new(root.join("state.json"))
        .save(&state)
        .unwrap();

    let spool = root.join("callbacks").join(launch);
    callbacks::initialize(
        &spool,
        &callbacks::Manifest {
            routing_key: callbacks::RoutingKey(id.0),
            provider: Provider::Agy,
            launch_id: launch.into(),
        },
    )
    .unwrap();
    let binary = std::env::current_exe().unwrap();
    agy::project_hooks::install(&project, &binary).unwrap();
    let settings = agy::statusline::install(&spool, &project, &binary, &[], false).unwrap();
    let role = "Coordinate the team room as lead.";
    crate::messaging::orchestration::write_prompt(&spool, role).unwrap();
    let inputs = Arc::new(Mutex::new(Vec::new()));
    let open = |info| {
        let mut native = crate::terminal::TerminalState::new(
            crate::utils::ids::TerminalId::alloc(),
            root.join("project"),
        );
        native.detected_agent = Some(crate::agents::AgentKind::Antigravity);
        Worker::open(
            root.clone(),
            Box::new(RecordingTerminal {
                native,
                observe_session_reports: pending_prior_start,
                info,
                inputs: Arc::clone(&inputs),
            }),
        )
        .unwrap()
    };

    let mut first = open(original.clone());
    first.tick().unwrap();
    assert!(spool.join("launch-prompt-attempted").is_file());
    assert_eq!(inputs.lock().unwrap().len(), 1);
    assert!(inputs.lock().unwrap()[0].1.contains(role));
    assert!(first
        .state
        .agent(id)
        .unwrap()
        .runtime_identity
        .session_id
        .is_none());
    if pending_prior_start {
        // This is the normal capture entry point used by AGY's SessionStart hook.
        // The last coordinator tick and the saved terminal snapshot both predate the hook.
        callbacks::append(
            &spool,
            launch,
            Provider::Agy,
            json!({"hookEventName": "SessionStart", "conversationId": PRIOR_SESSION}),
            &[
                crate::platform::ProcessInstance {
                    pid: 42103,
                    birth: 8,
                },
                crate::platform::ProcessInstance {
                    pid: 42102,
                    birth: 7,
                },
                crate::platform::ProcessInstance {
                    pid: 42101,
                    birth: 6,
                },
            ],
            false,
        )
        .unwrap();
        assert_eq!(callbacks::records(&spool).unwrap().len(), 1);
    }
    drop(first);

    // The terminal snapshot has the managed launch, but no first SessionStart yet.
    let facts = NativeResumeFacts {
        agent_name: Some(name),
        managed_agent: Some("agy".into()),
        session: None,
    };
    let saved_argv = vec![
        "agy".into(),
        "--settings".into(),
        settings.to_string_lossy().into(),
    ];
    let plan = unstarted_plan(&facts, Some(&saved_argv)).unwrap();
    let ctx = NativeResumeContext {
        root: Some(root.clone()),
        session_name: Some("bus".into()),
        config_root: root.join("herdr-config"),
        project,
        binary,
    };
    let extras = for_native_resume(&ctx, &facts, &plan).unwrap();
    assert_eq!(plan.argv, ["agy"]);
    assert!(extras
        .env
        .iter()
        .any(|(key, value)| key == "BUS_LAUNCH_ID" && value == launch));
    assert!(extras
        .args
        .windows(2)
        .any(|args| args[0] == "--settings" && args[1] == settings.to_string_lossy()));
    if let Some(saved) = &extras.session {
        assert!(pending_prior_start);
        assert_eq!(saved.session_ref.value, PRIOR_SESSION);
        let recovered =
            crate::agents::resume::catalog::plan(&saved.source, &saved.agent, &saved.session_ref)
                .unwrap();
        assert_eq!(recovered.argv, ["agy", "--conversation", PRIOR_SESSION]);
        std::fs::remove_dir_all(&root).unwrap();
        return;
    }
    assert!(extras.session.is_none());
    assert!(!extras.args.iter().any(|arg| arg == "--conversation"));

    let mut restored = original;
    restored.terminal_id = "new-terminal".into();
    restored.generation = 2;
    let mut second = open(restored);
    let req = queue(&mut second, master, id, "First room task after restart.");
    for _ in 0..100 {
        second.tick().unwrap();
        if inputs.lock().unwrap().len() > 1 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let restored = second.state.agent(id).unwrap();
    assert_eq!(
        restored.runtime_identity.terminal_id.as_deref(),
        Some("new-terminal")
    );
    assert_eq!(restored.orchestrates, Some(work_room));
    let bound = restored.runtime_identity.session_id.clone();
    let observed = inputs.lock().unwrap().clone();
    let phase = second.state.request(req).unwrap().phase;
    drop(second);
    std::fs::remove_dir_all(root).unwrap();
    if pending_prior_start {
        assert!(
            bound.as_deref() != Some(PRIOR_SESSION),
            "bare AGY restore selected no conversation; binding after retired hook: {bound:?}; first input on replacement: {:?}; room request: {phase:?}",
            observed.get(1)
        );
    }
    assert!(
        observed.len() > 1,
        "the restored terminal received no input, request phase {phase:?}"
    );
    assert!(
        observed.get(1).is_some_and(|(terminal, text)| terminal == "new-terminal" && text.contains(role)),
        "the fresh AGY process needs its role before the room task; first input on new terminal: {:?}; room request: {phase:?}",
        observed.get(1)
    );
}
