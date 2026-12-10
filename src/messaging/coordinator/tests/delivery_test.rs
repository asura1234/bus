use super::*;

fn composer_busy() -> Result<ResponseResult, TransportError> {
    Err(TransportError {
        timestamps: Default::default(),
        message: "Waiting for the developer's composer".into(),
        code: Some(crate::protocol::api::AGENT_COMPOSER_BUSY.into()),
        definitely_rejected: true,
    })
}

fn composer_available() -> Result<ResponseResult, TransportError> {
    Ok(ResponseResult::AgentPrompted {
        agent: native_info("pane", "codex", "session"),
        timestamps: Default::default(),
        discarded_aborted_payload: false,
    })
}

struct LaunchPromptTransport(Arc<Mutex<Vec<String>>>);

impl Transport for LaunchPromptTransport {
    fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
        match method {
            Method::AgentPromptIfIdle(params) | Method::AgentPromptIfIdleAtGeneration(params) => {
                self.0.lock().unwrap().push(params.text);
                Ok(ResponseResult::AgentPrompted {
                    agent: native_info("pane", "provider", "session"),
                    timestamps: Default::default(),
                    discarded_aborted_payload: false,
                })
            }
            Method::AgentPromptIfUnbound(params)
            | Method::AgentPromptIfUnboundAtGeneration(params) => {
                self.0.lock().unwrap().push(params.text);
                Ok(ResponseResult::AgentPrompted {
                    agent: native_info("pane", "provider", "session"),
                    timestamps: Default::default(),
                    discarded_aborted_payload: false,
                })
            }
            other => panic!("unexpected launch-prompt call: {other:?}"),
        }
    }
}

fn multi_recipient_delivery(provider: Provider) {
    let (mut worker, agent, room, dir, _) = fixture(provider, vec![]);
    let prompts = Arc::new(Mutex::new(Vec::new()));
    worker.transport = Box::new(LaunchPromptTransport(Arc::clone(&prompts)));
    let mut state = worker.state.clone();
    let peer = state
        .create_agent(room, "app master 2", Provider::Codex, dir.clone(), None)
        .unwrap();
    state.rename_agent(agent, "bus master 2").unwrap();
    let mut single = state.clone();
    let single_id = single
        .submit_message_from(
            room,
            Draft {
                text: "single task".into(),
                files: Vec::new(),
                recipient_ids: [agent].into(),
            },
            Author::Developer,
            io::now_ms(),
        )
        .unwrap()[0];
    let single_message = single.request(single_id).unwrap().prompt.id.0;
    assert_eq!(
        single.render_request_payload(single_id).unwrap(),
        format!(
            "[Bus message {single_message} from you (room {})]\nsingle task",
            room.0
        ),
        "{provider:?} single-recipient header must keep the request room"
    );
    let requests = state
        .submit_message_from(
            room,
            Draft {
                text: "coordinate once".into(),
                files: Vec::new(),
                recipient_ids: [peer, agent].into(),
            },
            Author::Developer,
            io::now_ms(),
        )
        .unwrap();
    let message = state.request(requests[0]).unwrap().prompt.id.0;
    worker.save(state).unwrap();
    worker.submit_ready().unwrap();
    let expected = format!(
        "[Bus message {message} from you (room {}) to app master 2, bus master 2]\ncoordinate once",
        room.0
    );
    assert_eq!(
        prompts.lock().unwrap().as_slice(),
        std::slice::from_ref(&expected),
        "{provider:?}"
    );
    // The other recipient uses the identical builder, even before its pane exists.
    assert_eq!(
        worker.state.render_request_payload(requests[0]).unwrap(),
        expected
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn multi_recipient_claude_delivery() {
    multi_recipient_delivery(Provider::ClaudeCode);
}

#[test]
fn multi_recipient_codex_delivery() {
    multi_recipient_delivery(Provider::Codex);
}

#[test]
fn multi_recipient_cursor_delivery() {
    multi_recipient_delivery(Provider::Cursor);
}

#[test]
fn multi_recipient_grok_delivery() {
    multi_recipient_delivery(Provider::Grok);
}

#[test]
fn multi_recipient_kimi_delivery() {
    multi_recipient_delivery(Provider::Kimi);
}

#[test]
fn cursor_and_grok_launch_prompts_type_once_without_room_history_or_resume_replay() {
    for provider in [Provider::Cursor, Provider::Grok] {
        let (mut worker, agent, room, dir, _) = fixture(provider, vec![]);
        let prompts = Arc::new(Mutex::new(Vec::new()));
        worker.transport = Box::new(LaunchPromptTransport(Arc::clone(&prompts)));
        orchestrator::write_prompt(&dir.join("callbacks/launch"), "Worker launch instructions")
            .unwrap();
        worker
            .state
            .observe_status(agent, RuntimeStatus::Working, 2)
            .unwrap();
        worker.submit_ready().unwrap();
        assert!(prompts.lock().unwrap().is_empty());
        worker
            .state
            .observe_status(agent, RuntimeStatus::Idle, 3)
            .unwrap();
        worker.submit_ready().unwrap();
        assert_eq!(prompts.lock().unwrap().len(), 1);
        let typed = prompts.lock().unwrap()[0].clone();
        assert!(typed.contains("Worker launch instructions"));
        assert!(!typed.contains("reply briefly that you are ready"));
        assert_eq!(worker.state.requests().count(), 0);
        assert!(worker
            .state
            .notices(room)
            .all(|notice| !notice.text.contains("Worker launch instructions")));
        drop(worker);

        let mut recovered = Worker::open(
            dir.clone(),
            Box::new(LaunchPromptTransport(Arc::clone(&prompts))),
        )
        .unwrap();
        recovered
            .state
            .observe_status(agent, RuntimeStatus::Idle, 4)
            .unwrap();
        recovered.submit_ready().unwrap();
        assert_eq!(prompts.lock().unwrap().len(), 1);
        drop(recovered);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn agy_orchestrator_launch_prompt_delivers_once_on_fresh_and_adopted_sessions() {
    for adopted in [false, true] {
        let (mut worker, _, work_room, dir, _) = fixture(Provider::Agy, vec![]);
        let master = worker.state.ensure_master_room();
        let prompts = Arc::new(Mutex::new(Vec::new()));
        worker.transport = Box::new(LaunchPromptTransport(Arc::clone(&prompts)));
        let orch = worker
            .state
            .create_agent(master, "agy-orch", Provider::Agy, dir.clone(), None)
            .unwrap();
        worker.state.bind_orchestrator(orch, work_room).unwrap();
        worker
            .state
            .set_agent_runtime_identity(
                orch,
                AgentRuntimeIdentity {
                    launch_id: Some("orch-launch".into()),
                    terminal_id: Some("orch-term".into()),
                    pane_id: Some("orch-pane".into()),
                    session_id: adopted.then(|| "160d1f8b-9023-44b8-9bc7-24333effb185".into()),
                },
            )
            .unwrap();
        worker.state.confirm_hook_setup(orch).unwrap();
        worker
            .state
            .observe_status(orch, RuntimeStatus::Idle, 2)
            .unwrap();
        worker.save(worker.state.clone()).unwrap();

        let spool = dir.join("callbacks/orch-launch");
        std::fs::create_dir_all(&spool).unwrap();
        if adopted {
            std::fs::write(
                spool.join("adopted-session"),
                "160d1f8b-9023-44b8-9bc7-24333effb185",
            )
            .unwrap();
        }
        let instructions = format!("Orchestrate test (id {}) as agy-orch.", work_room.0);
        orchestrator::write_prompt(&spool, &instructions).unwrap();

        worker.submit_ready().unwrap();
        assert_eq!(prompts.lock().unwrap().len(), 1, "adopted={adopted}");
        let typed = prompts.lock().unwrap()[0].clone();
        assert!(typed.contains(&instructions), "{typed}");
        assert!(typed.contains("Bus: this is your system prompt"), "{typed}");
        assert_eq!(worker.state.requests().count(), 0);
        assert!(spool.join("launch-prompt-attempted").exists());
        drop(worker);

        let mut recovered = Worker::open(
            dir.clone(),
            Box::new(LaunchPromptTransport(Arc::clone(&prompts))),
        )
        .unwrap();
        recovered
            .state
            .observe_status(orch, RuntimeStatus::Idle, 4)
            .unwrap();
        recovered.submit_ready().unwrap();
        assert_eq!(
            prompts.lock().unwrap().len(),
            1,
            "cold resume must not replay launch prompt (adopted={adopted})"
        );
        assert_eq!(
            recovered.state.agent(orch).unwrap().orchestrates,
            Some(work_room)
        );
        drop(recovered);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

struct LaunchPromptOutcomeTransport {
    prompts: Arc<Mutex<Vec<String>>>,
    outcomes: VecDeque<Result<ResponseResult, TransportError>>,
}

impl Transport for LaunchPromptOutcomeTransport {
    fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
        match method {
            Method::AgentPromptIfIdle(params) | Method::AgentPromptIfIdleAtGeneration(params) => {
                self.prompts.lock().unwrap().push(params.text);
                self.outcomes
                    .pop_front()
                    .expect("unexpected extra launch-prompt attempt")
            }
            other => panic!("unexpected launch-prompt call: {other:?}"),
        }
    }
}

#[test]
fn launch_prompt_submission_failure_is_visible_without_room_history() {
    for provider in [Provider::Cursor, Provider::Grok] {
        let (mut worker, agent, room, dir, _) = fixture(provider, vec![]);
        let prompts = Arc::new(Mutex::new(Vec::new()));
        worker.transport = Box::new(LaunchPromptOutcomeTransport {
            prompts: Arc::clone(&prompts),
            outcomes: vec![Err(TransportError {
                timestamps: Default::default(),
                message: "lost launch-prompt response".into(),
                code: Some("timeout".into()),
                definitely_rejected: false,
            })]
            .into(),
        });
        orchestrator::write_prompt(&dir.join("callbacks/launch"), "Worker launch instructions")
            .unwrap();
        worker.submit_ready().unwrap();
        let failed = worker.state.agent(agent).unwrap();
        assert_eq!(
            failed.actionable_error.as_deref(),
            Some("Submit outcome unknown; no automatic retry: lost launch-prompt response")
        );
        assert_eq!(failed.status, RuntimeStatus::Idle);
        assert_eq!(worker.state.requests().count(), 0);
        assert_eq!(worker.state.notices(room).count(), 0);
        assert_eq!(prompts.lock().unwrap().len(), 1);
        assert!(dir
            .join("callbacks/launch/launch-prompt-attempted")
            .exists());
        drop(worker);

        let mut recovered = Worker::open(
            dir.clone(),
            Box::new(LaunchPromptOutcomeTransport {
                prompts: Arc::clone(&prompts),
                outcomes: VecDeque::new(),
            }),
        )
        .unwrap();
        recovered
            .state
            .observe_status(agent, RuntimeStatus::Idle, 4)
            .unwrap();
        recovered.submit_ready().unwrap();
        assert_eq!(prompts.lock().unwrap().len(), 1);
        assert!(recovered
            .state
            .agent(agent)
            .unwrap()
            .actionable_error
            .as_deref()
            .is_some_and(|error| error.contains("lost launch-prompt response")));
        drop(recovered);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn uncertain_launch_prompt_failure_is_visible_or_retried() {
    for provider in [Provider::Cursor, Provider::Grok] {
        let (mut worker, agent, room, dir, _) = fixture(provider, vec![]);
        let prompts = Arc::new(Mutex::new(Vec::new()));
        worker.transport = Box::new(LaunchPromptOutcomeTransport {
            prompts: Arc::clone(&prompts),
            outcomes: vec![Ok(ResponseResult::Ok {})].into(),
        });
        orchestrator::write_prompt(&dir.join("callbacks/launch"), "Worker launch instructions")
            .unwrap();
        worker.submit_ready().unwrap();
        assert!(worker
            .state
            .agent(agent)
            .unwrap()
            .actionable_error
            .as_deref()
            .is_some_and(
                |error| error.starts_with("Unexpected submit response; no automatic retry:")
            ));
        assert_eq!(worker.state.requests().count(), 0);
        assert_eq!(worker.state.notices(room).count(), 0);
        assert!(dir
            .join("callbacks/launch/launch-prompt-attempted")
            .exists());
        worker.submit_ready().unwrap();
        assert_eq!(prompts.lock().unwrap().len(), 1);
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn rejected_launch_prompt_is_visible_and_retries_once_after_recovery() {
    for provider in [Provider::Cursor, Provider::Grok] {
        for (code, failed_status) in [
            ("agent_blocked", RuntimeStatus::Blocked),
            ("agent_not_found", RuntimeStatus::Unavailable),
        ] {
            let (mut worker, agent, room, dir, _) = fixture(provider, vec![]);
            let prompts = Arc::new(Mutex::new(Vec::new()));
            worker.transport = Box::new(LaunchPromptOutcomeTransport {
                prompts: Arc::clone(&prompts),
                outcomes: vec![
                    Err(TransportError {
                        timestamps: Default::default(),
                        message: format!("{code} while typing launch prompt"),
                        code: Some(code.into()),
                        definitely_rejected: true,
                    }),
                    Ok(ResponseResult::AgentPrompted {
                        agent: native_info("pane", "provider", "session"),
                        timestamps: Default::default(),
                        discarded_aborted_payload: false,
                    }),
                ]
                .into(),
            });
            orchestrator::write_prompt(&dir.join("callbacks/launch"), "Worker launch instructions")
                .unwrap();
            worker.submit_ready().unwrap();
            let failed = worker.state.agent(agent).unwrap();
            assert_eq!(failed.status, failed_status);
            assert!(
                failed
                    .actionable_error
                    .as_deref()
                    .is_some_and(|error| error.contains(code)),
                "{:?}",
                failed.actionable_error
            );
            assert!(!dir
                .join("callbacks/launch/launch-prompt-attempted")
                .exists());
            assert_eq!(worker.state.requests().count(), 0);
            assert_eq!(worker.state.notices(room).count(), 0);

            worker
                .state
                .observe_status(agent, RuntimeStatus::Idle, 4)
                .unwrap();
            worker.submit_ready().unwrap();
            assert_eq!(prompts.lock().unwrap().len(), 2);
            {
                let prompts = prompts.lock().unwrap();
                assert_eq!(prompts[0], prompts[1]);
            }
            assert!(worker
                .state
                .agent(agent)
                .unwrap()
                .actionable_error
                .is_none());
            worker.submit_ready().unwrap();
            assert_eq!(prompts.lock().unwrap().len(), 2);
            assert_eq!(worker.state.requests().count(), 0);
            assert_eq!(worker.state.notices(room).count(), 0);
            drop(worker);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}

#[test]
fn occupied_composer_retains_fifo_without_failure_or_expiry_across_reload() {
    for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Cursor] {
        let (mut worker, agent, room, dir, calls) = fixture(
            provider,
            vec![composer_busy(), composer_busy(), composer_available()],
        );
        let first = queue(&mut worker, room, agent, "first");
        let second = queue(&mut worker, room, agent, "second");
        worker.submit_ready().unwrap();
        assert_eq!(worker.state.queued_requests(agent), &[first, second]);
        assert!(worker
            .state
            .agent(agent)
            .unwrap()
            .actionable_error
            .is_none());
        assert_eq!(
            worker.state.agent(agent).unwrap().wait_reason(),
            Some("composer_busy")
        );
        let mut restored = JsonStore::new(dir.join("state.json"))
            .load()
            .unwrap()
            .unwrap();
        let future = io::now_ms() + 10 * crate::messaging::model::QUEUED_STALL_MS;
        assert!(restored
            .expire_stalled_queued_requests(future)
            .unwrap()
            .is_empty());
        worker.save(restored).unwrap();
        // A repeated occupied observation can coalesce a waited queue, but
        // rollback must restore every member in its original order.
        worker.submit_ready().unwrap();
        assert_eq!(worker.state.queued_requests(agent), &[first, second]);
        assert!(worker
            .state
            .agent(agent)
            .unwrap()
            .actionable_error
            .is_none());
        for id in [first, second] {
            assert_eq!(
                worker.state.request(id).unwrap().phase,
                RequestPhase::Queued
            );
            assert!(worker.state.request(id).unwrap().failure_reason.is_none());
        }
        assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
        assert_eq!(worker.state.notices(room).count(), 0);
        worker.submit_ready().unwrap();
        assert_eq!(calls.lock().unwrap().len(), 3);
        assert!(worker.state.queued_requests(agent).is_empty());
        assert_eq!(
            worker.state.request(first).unwrap().phase,
            RequestPhase::Active
        );
        assert_eq!(worker.state.request(second).unwrap().group, Some(first));
        assert_eq!(worker.state.agent(agent).unwrap().delivery_rejection, None);
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn occupied_composer_retries_steering_without_changing_the_lead_turn() {
    for (provider, lead_finishes) in [Provider::ClaudeCode, Provider::Codex, Provider::Cursor]
        .into_iter()
        .flat_map(|provider| [false, true].map(|ends| (provider, ends)))
    {
        let (mut worker, agent, room, dir, calls) = fixture(
            provider,
            vec![composer_available(), composer_busy(), composer_available()],
        );
        let lead = queue(&mut worker, room, agent, "lead");
        worker.submit_ready().unwrap();
        let hook = match provider {
            Provider::ClaudeCode
            | Provider::ClaudeDs
            | Provider::ClaudeArgon
            | Provider::ClaudeGpt => {
                json!({"hook_event_name":"UserPromptSubmit","session_id":"session","prompt_id":"turn","prompt":"lead"})
            }
            Provider::Codex => {
                json!({"hook_event_name":"UserPromptSubmit","session_id":"session","turn_id":"turn","prompt":"lead"})
            }
            Provider::Cursor => {
                json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"session","generation_id":"turn","prompt":"lead"})
            }
            Provider::Grok => {
                json!({"hookEventName":"before_agent","sessionId":"session","promptId":"turn","prompt":"lead"})
            }
            Provider::Kimi | Provider::Agy => {
                panic!("this fixture covers the original steering providers")
            }
            #[cfg(feature = "dev-tools")]
            Provider::Fake => {
                json!({"event":"started","session":"session","turn":"turn","prompt":"lead"})
            }
        };
        record(&dir, provider, hook);
        worker
            .consume_callbacks(agent, &dir.join("callbacks/launch"))
            .unwrap();
        worker
            .state
            .observe_status(agent, RuntimeStatus::Working, io::now_ms())
            .unwrap();
        let follow = queue(&mut worker, room, agent, "follow");
        let revision = worker
            .state
            .request(lead)
            .unwrap()
            .submission_status_revision;
        worker.submit_ready().unwrap();
        assert_eq!(
            worker.state.agent(agent).unwrap().current_request,
            Some(lead)
        );
        assert_eq!(
            worker
                .state
                .request(lead)
                .unwrap()
                .submission_status_revision,
            revision
        );
        assert_eq!(worker.state.queued_requests(agent), &[follow]);
        assert_eq!(worker.state.request(follow).unwrap().group, None);
        assert!(!worker.state.request(follow).unwrap().steered);
        assert!(worker
            .state
            .agent(agent)
            .unwrap()
            .actionable_error
            .is_none());
        if lead_finishes {
            // A finished lead must settle; it cannot be revived by another
            // Working observation just to retry the held steering message.
            worker
                .state
                .observe_status(agent, RuntimeStatus::Idle, io::now_ms())
                .unwrap();
            let future = io::now_ms() + 10 * crate::messaging::model::QUEUED_STALL_MS;
            worker.expire_queued_requests(future).unwrap();
            assert_eq!(worker.state.queued_requests(agent), &[follow]);
            assert_eq!(
                worker.state.settle_ended_request(agent, future, |_| {
                    Some(crate::messaging::model::RecordedTurnEnd::Final {
                        turn_id: "turn".into(),
                        text: "lead final".into(),
                        prompts: vec!["lead".into()],
                    })
                }),
                Some(lead)
            );
            assert_eq!(
                worker.state.request(lead).unwrap().phase,
                RequestPhase::Completed
            );
        }
        worker.submit_ready().unwrap();
        assert_eq!(calls.lock().unwrap().len(), 3);
        assert_eq!(
            worker.state.request(follow).unwrap().phase,
            RequestPhase::Active
        );
        assert_eq!(
            worker.state.request(follow).unwrap().group,
            (!lead_finishes).then_some(lead)
        );
        assert_eq!(
            worker.state.agent(agent).unwrap().current_request,
            Some(if lead_finishes { follow } else { lead })
        );
        assert_eq!(worker.state.agent(agent).unwrap().delivery_rejection, None);
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn delivery_logs_correlate_submission_callback_and_persisted_reply() {
    let capture = crate::utils::logging::test_capture::Capture::default();
    capture.run(|| {
        let (mut worker, agent, room, dir, _) = fixture(Provider::Codex, vec![]);
        let request = queue(&mut worker, room, agent, "PRIVATE_PROMPT");
        worker.submit_ready().unwrap(); // Fake transport's unknown response is deliberately uncertain.
        record(&dir, Provider::Codex, json!({"hook_event_name":"UserPromptSubmit","session_id":"session","turn_id":"turn","prompt":"PRIVATE_PROMPT"}));
        record(&dir, Provider::Codex, json!({"hook_event_name":"Stop","session_id":"session","turn_id":"turn","last_assistant_message":"PRIVATE_REPLY"}));
        worker.consume_callbacks(agent, &dir.join("callbacks/launch")).unwrap();
        let mut state = worker.state.clone();
        state.observe_status(agent, RuntimeStatus::Idle, 100).unwrap();
        worker.save(state).unwrap();
        let settled = worker.state.request(request).unwrap();
        assert_eq!(settled.phase, RequestPhase::Completed);
        assert!(settled.reply().is_some_and(|reply| !reply.text.trim().is_empty()), "{settled:?}");
        let logs = capture.text();
        for event in ["bus.delivery.start", "bus.delivery.result", "bus.callback.observed", "bus.callback.correlated"] {
            assert!(logs.contains(event), "missing {event}: {logs}");
        }
        assert!(
            !logs.contains("bus.reply.persisted"),
            "a turn final is not a persisted reply: {logs}"
        );
        assert!(logs.contains("uncertain"), "{logs}");
        assert!(logs.contains("request_id=4"), "{logs}");
        assert!(!logs.contains("PRIVATE_PROMPT") && !logs.contains("PRIVATE_REPLY"), "{logs}");
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn provider_start_hooks_bind_when_terminal_trims_trailing_prompt_whitespace() {
    for provider in [Provider::ClaudeCode, Provider::Codex, Provider::Cursor] {
        let (mut worker, agent, room, dir, _) = fixture(provider, vec![]);
        let request = queue(&mut worker, room, agent, "round trip payload ");
        worker.submit_ready().unwrap();
        let prompt = worker
            .state
            .request(request)
            .unwrap()
            .submitted_payload
            .as_ref()
            .unwrap()
            .trim_end();
        let callback = match provider {
            crate::agents::providers::ProviderKind::Grok
            | crate::agents::providers::ProviderKind::Kimi
            | crate::agents::providers::ProviderKind::Agy => {
                panic!("This fixture covers the original providers; use dedicated Grok tests")
            }
            Provider::ClaudeCode
            | Provider::ClaudeDs
            | Provider::ClaudeArgon
            | Provider::ClaudeGpt => json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "session",
                "prompt_id": "turn",
                "prompt": prompt
            }),
            Provider::Codex => json!({
                "hook_event_name": "UserPromptSubmit",
                "session_id": "session",
                "turn_id": "turn",
                "prompt": prompt
            }),
            Provider::Cursor => json!({
                "hook_event_name": "beforeSubmitPrompt",
                "conversation_id": "session",
                "generation_id": "turn",
                "prompt": prompt
            }),
            #[cfg(feature = "dev-tools")]
            Provider::Fake => {
                json!({"event":"started","session":"session","turn":"turn","prompt":prompt})
            }
        };
        record(&dir, provider, callback);
        worker
            .consume_callbacks(agent, &dir.join("callbacks/launch"))
            .unwrap();

        assert!(
            worker.state.request(request).unwrap().trusted_start_bound,
            "terminal-trimmed prompt must bind for {provider:?}"
        );
        assert!(worker
            .state
            .agent(agent)
            .unwrap()
            .actionable_error
            .is_none());
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn delivery_logs_do_not_claim_reply_persisted_when_storage_fails() {
    let capture = crate::utils::logging::test_capture::Capture::default();
    let (mut worker, agent, room, dir, _) = fixture(Provider::Codex, vec![]);
    let request = queue(&mut worker, room, agent, "PRIVATE_PROMPT");
    worker.submit_ready().unwrap();
    record(
        &dir,
        Provider::Codex,
        json!({"hook_event_name":"UserPromptSubmit","session_id":"session","turn_id":"turn","prompt":"PRIVATE_PROMPT"}),
    );
    record(
        &dir,
        Provider::Codex,
        json!({"hook_event_name":"Stop","session_id":"session","turn_id":"turn","last_assistant_message":"PRIVATE_REPLY"}),
    );
    std::fs::rename(worker.store.path(), dir.join("original-state.json")).unwrap();
    std::fs::create_dir(worker.store.path()).unwrap();
    capture.run(|| {
        assert!(worker
            .consume_callbacks(agent, &dir.join("callbacks/launch"))
            .is_err());
    });
    assert_ne!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Completed
    );
    let logs = capture.text();
    assert!(logs.contains("bus.storage.failed"), "{logs}");
    assert!(!logs.contains("bus.reply.persisted"), "{logs}");
    assert!(!logs.contains("PRIVATE_"), "{logs}");
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn codex_first_room_prompt_does_not_wait_for_its_deferred_session_start() {
    let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
    let mut identity = worker.state.agent(agent).unwrap().runtime_identity.clone();
    identity.session_id = None;
    worker
        .state
        .set_agent_runtime_identity(agent, identity)
        .unwrap();
    worker.save(worker.state.clone()).unwrap();
    fresh_idle_poll(&mut worker, agent);
    queue(&mut worker, room, agent, "first real prompt");
    worker.submit_ready().unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["agent.prompt_if_unbound_at_generation"]
    );
    // An uncertain first submit remains owned; it must not bootstrap twice.
    worker.submit_ready().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
    drop(worker);
    let recovered_calls = Arc::new(Mutex::new(Vec::new()));
    let fake = FakeTransport {
        replies: VecDeque::new(),
        calls: recovered_calls.clone(),
        state_path: dir.join("state.json"),
    };
    let mut recovered = Worker::open(dir.clone(), Box::new(fake)).unwrap();
    recovered
        .state
        .observe_status(agent, RuntimeStatus::Idle, 10)
        .unwrap();
    queue(&mut recovered, room, agent, "second must wait");
    recovered.submit_ready().unwrap();
    assert!(recovered_calls.lock().unwrap().is_empty());
    assert!(recovered
        .state
        .agent(agent)
        .unwrap()
        .current_request
        .is_some());
    drop(recovered);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn codex_idle_under_a_visible_dialog_keeps_its_message_queued() {
    // A fresh Codex reports Idle under its startup update chooser; a message
    // typed there picks "Update now" and is lost with submission_unconfirmed.
    let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
    let mut identity = worker.state.agent(agent).unwrap().runtime_identity.clone();
    identity.session_id = None;
    worker
        .state
        .set_agent_runtime_identity(agent, identity)
        .unwrap();
    worker
        .state
        .observe_dialog(
            agent,
            true,
            worker.state.agent(agent).unwrap().observed_at_ms,
        )
        .unwrap();
    worker.save(worker.state.clone()).unwrap();
    let request = queue(&mut worker, room, agent, "brief");
    worker.submit_ready().unwrap();
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Queued
    );
    worker
        .state
        .observe_dialog(
            agent,
            false,
            worker.state.agent(agent).unwrap().observed_at_ms,
        )
        .unwrap();
    worker.submit_ready().unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        vec!["agent.prompt_if_unbound_at_generation"]
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn deferred_codex_start_and_final_survive_background_sessions_without_rebinding() {
    let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
    let mut identity = worker.state.agent(agent).unwrap().runtime_identity.clone();
    identity.session_id = None;
    worker
        .state
        .set_agent_runtime_identity(agent, identity)
        .unwrap();
    worker.save(worker.state.clone()).unwrap();
    let request = queue(&mut worker, room, agent, "first room prompt");
    worker.submit_ready().unwrap();
    for value in [
        json!({"hook_event_name":"SessionStart","session_id":"title-session","transcript_path":null}),
        json!({"hook_event_name":"SessionStart","session_id":"root-session"}),
        json!({"hook_event_name":"UserPromptSubmit","session_id":"root-session","turn_id":"root-turn","prompt":"first room prompt"}),
        json!({"hook_event_name":"Stop","session_id":"root-session","turn_id":"root-turn","last_assistant_message":"ROOT_FINAL"}),
        json!({"hook_event_name":"SessionStart","session_id":"memory-session","transcript_path":null}),
        json!({"hook_event_name":"Stop","session_id":"title-session","turn_id":"title-turn","last_assistant_message":"wrong title","transcript_path":null}),
    ] {
        record(&dir, Provider::Codex, value);
    }
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 100)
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
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    assert_eq!(
        worker
            .state
            .agent(agent)
            .unwrap()
            .runtime_identity
            .session_id
            .as_deref(),
        Some("root-session")
    );
    assert!(
        !worker
            .state
            .agent(agent)
            .unwrap()
            .session_binding_invalidated
    );
    worker.submit_ready().unwrap();
    assert_eq!(
        *calls.lock().unwrap(),
        vec![
            "agent.prompt_if_unbound_at_generation",
            "pane.report_agent_session"
        ]
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn session_start_reports_bind_through_native_provider_session_adapter() {
    struct NativeSessionTransport(
        Arc<Mutex<Option<crate::agents::resume::catalog::AgentSessionRef>>>,
    );
    impl Transport for NativeSessionTransport {
        fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
            if let Method::PaneReportAgentSession(params) = method {
                // The real API returns Ok even if this consumer rejects the source.
                // A transport-only mock would miss a silently discarded identity.
                *self.0.lock().unwrap() = crate::agents::resume::catalog::session_ref_from_report(
                    &params.source,
                    &params.agent,
                    params.agent_session_id,
                    params.agent_session_path,
                );
            }
            Ok(ResponseResult::Ok {})
        }
    }
    for provider in [Provider::Codex, Provider::ClaudeCode, Provider::Cursor] {
        let (mut worker, agent, _, dir, _) = fixture(provider, vec![]);
        let native_session = Arc::new(Mutex::new(None));
        worker.transport = Box::new(NativeSessionTransport(native_session.clone()));
        let mut identity = worker.state.agent(agent).unwrap().runtime_identity.clone();
        identity.session_id = None;
        worker
            .state
            .set_agent_runtime_identity(agent, identity)
            .unwrap();
        let callback = if provider == Provider::Cursor {
            json!({"hook_event_name":"sessionStart","conversation_id":"native-session"})
        } else {
            json!({"hook_event_name":"SessionStart","session_id":"native-session"})
        };
        record(&dir, provider, callback);
        worker
            .consume_callbacks(agent, &dir.join("callbacks/launch"))
            .unwrap();
        assert_eq!(
            native_session
                .lock()
                .unwrap()
                .as_ref()
                .map(|session| session.value.as_str()),
            Some("native-session"),
            "native session adapter must retain {provider:?} identity"
        );
        assert_eq!(
            worker
                .state
                .agent(agent)
                .unwrap()
                .runtime_identity
                .session_id
                .as_deref(),
            Some("native-session")
        );
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

/// The fixture polled at 1 ms. Bus fails a write it could not confirm once
/// its agent sits idle past its confirmation bound, so typing starts on the real clock.
fn fresh_idle_poll(worker: &mut Worker, agent: AgentId) {
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, io::now_ms())
        .unwrap();
}

#[test]
fn an_unconfirmed_write_is_failed_at_its_bound_and_the_next_message_is_typed() {
    let (mut worker, agent, room, dir, calls) = fixture(
        Provider::ClaudeCode,
        vec![
            Err(TransportError {
                timestamps: Default::default(),
                message: "Provider did not accept prompt before submission deadline".into(),
                code: Some("timeout".into()),
                definitely_rejected: false,
            }),
            Ok(ResponseResult::AgentPrompted {
                agent: serde_json::from_value(json!({
                    "terminal_id":"terminal", "pane_id":"pane", "agent":"claude",
                    "agent_status":"idle", "workspace_id":"workspace", "tab_id":"tab",
                    "focused":false, "revision":1
                }))
                .unwrap(),
                timestamps: Default::default(),
                discarded_aborted_payload: false,
            }),
        ],
    );
    fresh_idle_poll(&mut worker, agent);
    let lost = queue(&mut worker, room, agent, "worker final");
    let next = queue(&mut worker, room, agent, "blocked notice");
    worker.submit_ready().unwrap();
    assert!(worker.state.request(lost).unwrap().uncertain_outcome);
    // A swallowed Enter must not retain queue ownership for minutes.
    let bound = worker.state.request(lost).unwrap().progress_at_ms.unwrap() + 5_000;
    worker.expire_unconfirmed_submissions(bound).unwrap();
    let failed = worker.state.request(lost).unwrap();
    assert_eq!(failed.phase, RequestPhase::Abandoned);
    assert_eq!(
        failed.failure_reason.as_deref(),
        Some("submission_unconfirmed")
    );
    let durable = JsonStore::new(dir.join("state.json"))
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(durable.agent(agent).unwrap().current_request, None);
    assert_eq!(
        durable.request(lost).unwrap().failure_reason.as_deref(),
        Some("submission_unconfirmed")
    );
    worker.submit_ready().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 2);
    assert_eq!(
        worker.state.agent(agent).unwrap().current_request,
        Some(next)
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn operational_notice_unconfirmed_write_retains_unknown_outcome_without_chat() {
    let (mut worker, agent, room, dir, _calls) = fixture(
        Provider::ClaudeCode,
        vec![Err(TransportError {
            timestamps: Default::default(),
            message: "Provider did not accept prompt before submission deadline".into(),
            code: Some("timeout".into()),
            definitely_rejected: false,
        })],
    );
    fresh_idle_poll(&mut worker, agent);
    let lost = queue(&mut worker, room, agent, "worker final");
    worker.submit_ready().unwrap();
    assert!(worker.state.request(lost).unwrap().uncertain_outcome);
    let bound = worker.state.request(lost).unwrap().progress_at_ms.unwrap()
        + crate::messaging::model::DELIVERED_STALL_MS;
    assert!(worker.state.master_room().is_none_or(|master| worker
        .state
        .notices(master.id)
        .count()
        == 0));
    worker.expire_unconfirmed_submissions(bound - 1).unwrap();
    worker.expire_unconfirmed_submissions(bound).unwrap();
    let request = worker.state.request(lost).unwrap();
    assert_eq!(request.phase, RequestPhase::Abandoned);
    assert_eq!(
        request.failure_reason.as_deref(),
        Some("submission_unconfirmed")
    );
    assert!(request.uncertain_outcome);
    let error = worker
        .state
        .agent(agent)
        .unwrap()
        .actionable_error
        .as_deref()
        .unwrap();
    assert!(
        error.contains("outcome") && error.contains("unknown") && error.contains("will not retry"),
        "{error}"
    );
    assert!(worker.state.master_room().is_none_or(|master| worker
        .state
        .notices(master.id)
        .count()
        == 0));
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn uncertain_submission_survives_restart_and_never_retries() {
    let (mut worker, agent, room, dir, calls) = fixture(
        Provider::Codex,
        vec![Err(TransportError {
            timestamps: Default::default(),
            message: "lost response".into(),
            code: None,
            definitely_rejected: false,
        })],
    );
    fresh_idle_poll(&mut worker, agent);
    let request = queue(&mut worker, room, agent, "same");
    let next = queue(&mut worker, room, agent, "next");
    worker.submit_ready().unwrap();
    assert!(worker.state.request(request).unwrap().uncertain_outcome);
    worker.submit_ready().unwrap();
    assert_eq!(calls.lock().unwrap().len(), 1);
    drop(worker);
    let (transport_calls, no_replies) = (Arc::new(Mutex::new(Vec::new())), VecDeque::new());
    let fake = FakeTransport {
        replies: no_replies,
        calls: transport_calls.clone(),
        state_path: dir.join("state.json"),
    };
    let mut recovered = Worker::open(dir.clone(), Box::new(fake)).unwrap();
    recovered
        .state
        .observe_status(agent, RuntimeStatus::Idle, 3)
        .unwrap();
    recovered.submit_ready().unwrap();
    assert!(transport_calls.lock().unwrap().is_empty());
    assert_eq!(recovered.state.queued_requests(agent), &[next]);
    assert_eq!(
        recovered.state.agent(agent).unwrap().current_request,
        Some(request)
    );
    drop(recovered);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn uncertain_submission_rejects_wrong_session_start_binding() {
    let (mut worker, agent, room, dir, _) = fixture(
        Provider::Codex,
        vec![Err(TransportError {
            timestamps: Default::default(),
            message: "lost response".into(),
            code: None,
            definitely_rejected: false,
        })],
    );
    let request = queue(&mut worker, room, agent, "same");
    worker.submit_ready().unwrap();
    record(
        &dir,
        Provider::Codex,
        json!({"hook_event_name":"UserPromptSubmit","session_id":"wrong-session","turn_id":"wrong-turn","prompt":"same"}),
    );
    record(
        &dir,
        Provider::Codex,
        json!({"hook_event_name":"Stop","session_id":"wrong-session","turn_id":"wrong-turn","last_assistant_message":"wrong reply"}),
    );
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    assert!(!worker.state.request(request).unwrap().trusted_start_bound);
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    assert_eq!(
        worker.state.agent(agent).unwrap().current_request,
        Some(request)
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn changed_session_start_cannot_erase_and_rebind_known_identity() {
    let (mut worker, agent, room, dir, calls) = fixture(Provider::Codex, vec![]);
    queue(&mut worker, room, agent, "held after session changed");
    for _ in 0..2 {
        record(
            &dir,
            Provider::Codex,
            json!({"hook_event_name":"SessionStart","session_id":"other-session"}),
        );
        worker
            .consume_callbacks(agent, &dir.join("callbacks/launch"))
            .unwrap();
    }
    assert_eq!(
        worker
            .state
            .agent(agent)
            .unwrap()
            .runtime_identity
            .session_id
            .as_deref(),
        Some("session")
    );
    assert!(calls.lock().unwrap().is_empty());
    // A stale server identity/Idle observation must not reopen this launch.
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 10)
        .unwrap();
    worker.submit_ready().unwrap();
    assert!(calls.lock().unwrap().is_empty());
    assert!(worker.state.confirm_hook_setup(agent).is_err());
    worker.save(worker.state.clone()).unwrap();
    let mut reloaded = worker.store.load().unwrap().unwrap();
    assert!(reloaded.agent(agent).unwrap().session_binding_invalidated);
    assert!(reloaded.confirm_hook_setup(agent).is_err());
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cursor_stop_before_response_and_start_survives_detach_without_duplicate_reply() {
    let (mut worker, agent, room, dir, _) = fixture(
        Provider::Cursor,
        vec![Err(TransportError {
            timestamps: Default::default(),
            message: "unknown".into(),
            code: None,
            definitely_rejected: false,
        })],
    );
    let request = queue(&mut worker, room, agent, "same");
    worker.submit_ready().unwrap();
    let transcript = dir.join("cursor-session.jsonl");
    let completed_transcript = concat!(
            "{\"role\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"same\"}]}}\n",
            "{\"role\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"I will ask first.\"},{\"type\":\"tool_use\",\"name\":\"AskQuestion\"}]}}\n",
            "{\"role\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"real final\"}]}}\n",
            "{\"type\":\"turn_ended\",\"status\":\"success\"}\n",
    );
    // Cursor can publish hooks before its transcript writer finishes the turn.
    std::fs::write(
        &transcript,
        completed_transcript
            .lines()
            .take(2)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"stop","conversation_id":"session","generation_id":"turn","status":"completed"}),
    );
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"afterAgentResponse","conversation_id":"session","generation_id":"turn","text":"I will ask first.real final","transcript_path":transcript}),
    );
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    assert!(worker
        .state
        .agent(agent)
        .unwrap()
        .actionable_error
        .as_deref()
        .is_some_and(|message| message.contains("completed transcript")));
    assert_eq!(
        callbacks::records(&dir.join("callbacks/launch"))
            .unwrap()
            .len(),
        2
    );
    std::fs::write(&transcript, completed_transcript).unwrap();
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"session","generation_id":"turn","prompt":"same"}),
    );
    worker
        .state
        .observe_status(agent, RuntimeStatus::Blocked, 4)
        .unwrap();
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
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    worker
        .state
        .observe_status(agent, RuntimeStatus::Working, 5)
        .unwrap();
    worker
        .state
        .observe_status(agent, RuntimeStatus::Blocked, 6)
        .unwrap();
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 7)
        .unwrap();
    worker.save(worker.state.clone()).unwrap();
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    assert_eq!(worker.state.room(room).unwrap().unread_count, 0);
    // Replayed raw callbacks cannot increment unread again after a crash/delete boundary.
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"stop","conversation_id":"session","generation_id":"turn","status":"completed"}),
    );
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"afterAgentResponse","conversation_id":"session","generation_id":"turn","text":"I will ask first.real final","transcript_path":transcript}),
    );
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    assert_eq!(worker.state.room(room).unwrap().unread_count, 0);
    // A second request may complete on the same final text; each request
    // stores its own captured answer and neither adds unread.
    let next = queue(&mut worker, room, agent, "same");
    worker.submit_ready().unwrap();
    std::fs::write(
        &transcript,
        format!("{completed_transcript}{completed_transcript}"),
    )
    .unwrap();
    for value in [
        json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"session","generation_id":"turn-2","prompt":"same"}),
        json!({"hook_event_name":"stop","conversation_id":"session","generation_id":"turn-2","status":"completed"}),
        json!({"hook_event_name":"afterAgentResponse","conversation_id":"session","generation_id":"turn-2","text":"I will ask first.real final","transcript_path":transcript}),
    ] {
        record(&dir, Provider::Cursor, value);
    }
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 8)
        .unwrap();
    worker.save(worker.state.clone()).unwrap();
    for (id, turn) in [(request, "turn"), (next, "turn-2")] {
        let original = worker.state.request(id).unwrap();
        assert_eq!(original.phase, RequestPhase::Completed);
        assert_eq!(original.provider_turn_id.as_deref(), Some(turn));
        assert!(
            original
                .reply()
                .is_some_and(|reply| !reply.text.trim().is_empty()),
            "{original:?}"
        );
        assert!(original.failure_reason.is_none());
    }
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    assert_eq!(worker.state.room(room).unwrap().unread_count, 0);
    assert_eq!(worker.state.agent(agent).unwrap().current_request, None);
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn claude_still_requires_real_session_start_before_submission() {
    let (mut worker, agent, room, dir, calls) = fixture(Provider::ClaudeCode, vec![]);
    queue(&mut worker, room, agent, "queued");
    let mut identity = worker.state.agent(agent).unwrap().runtime_identity.clone();
    identity.session_id = None;
    worker
        .state
        .set_agent_runtime_identity(agent, identity)
        .unwrap();
    worker.save(worker.state.clone()).unwrap();
    worker.submit_ready().unwrap();
    assert!(calls.lock().unwrap().is_empty());
    record(
        &dir,
        Provider::ClaudeCode,
        json!({"hook_event_name":"SessionStart","session_id":"fresh-session"}),
    );
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    assert_eq!(
        worker
            .state
            .agent(agent)
            .unwrap()
            .runtime_identity
            .session_id
            .as_deref(),
        Some("fresh-session")
    );
    assert_eq!(*calls.lock().unwrap(), vec!["pane.report_agent_session"]);
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn claude_background_pending_reply_stays_active_until_its_trusted_continuation_settles() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
    let request = queue(&mut worker, room, agent, "review the plan");
    worker.submit_ready().unwrap();
    for value in [
        json!({"hook_event_name":"UserPromptSubmit","session_id":"session","prompt_id":"prompt-1","prompt":"review the plan"}),
        json!({"hook_event_name":"Stop","session_id":"session","prompt_id":"prompt-1","background_tasks":[{"task_id":"reviewer-1","status":"running"}],"session_crons":[]}),
    ] {
        record(&dir, Provider::ClaudeCode, value);
    }
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 20)
        .unwrap();
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Active
    );
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());

    for value in [
        json!({"hook_event_name":"UserPromptSubmit","session_id":"session","prompt_id":"prompt-2","prompt":"<task-notification>reviewer-1 finished</task-notification>"}),
        json!({"hook_event_name":"Stop","session_id":"session","prompt_id":"prompt-2","last_assistant_message":"Ready","background_tasks":[],"session_crons":[]}),
    ] {
        record(&dir, Provider::ClaudeCode, value);
    }
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();

    let settled = worker.state.request(request).unwrap();
    assert_eq!(settled.phase, RequestPhase::Completed);
    assert_eq!(settled.provider_turn_id.as_deref(), Some("prompt-2"));
    assert!(
        settled
            .reply()
            .is_some_and(|reply| !reply.text.trim().is_empty()),
        "{settled:?}"
    );
    assert!(settled.failure_reason.is_none());
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    let reloaded = JsonStore::new(dir.join("state.json"))
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(
        reloaded.request(request).unwrap().phase,
        RequestPhase::Completed
    );
    assert!(callbacks::records(&dir.join("callbacks/launch"))
        .unwrap()
        .is_empty());

    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn claude_task_notification_after_a_stop_with_a_running_shell_keeps_the_bus_reply() {
    // Consumed together, or the notification turn in a later pass.
    for split in [false, true] {
        let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
        let spool = dir.join("callbacks/launch");
        let request = queue(&mut worker, room, agent, "do the task");
        worker.submit_ready().unwrap();
        record(
            &dir,
            Provider::ClaudeCode,
            claude_start("prompt-1", "do the task"),
        );
        record(
            &dir,
            Provider::ClaudeCode,
            claude_stop(
                "prompt-1",
                "Task done",
                json!([{"id":"shell-1","type":"shell","status":"running"}]),
            ),
        );
        if split {
            worker.consume_callbacks(agent, &spool).unwrap();
        }
        for value in claude_task_notification_turn("prompt-2", json!([])) {
            record(&dir, Provider::ClaudeCode, value);
        }
        worker.consume_callbacks(agent, &spool).unwrap();
        worker
            .state
            .observe_status(agent, RuntimeStatus::Idle, 20)
            .unwrap();

        let settled = worker.state.request(request).unwrap();
        assert_eq!(settled.phase, RequestPhase::Completed, "split={split}");
        assert_eq!(settled.provider_turn_id.as_deref(), Some("prompt-1"));
        assert!(
            settled
                .reply()
                .is_some_and(|reply| !reply.text.trim().is_empty()),
            "split={split} {settled:?}"
        );
        assert!(settled.failure_reason.is_none(), "split={split}");
        assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
        assert_eq!(worker.state.agent(agent).unwrap().actionable_error, None);
        assert!(callbacks::records(&spool).unwrap().is_empty());
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn claude_unrelated_turns_never_error_or_block_the_next_request() {
    // The notification turn may end while a monitor it started still runs.
    for background in [
        json!([]),
        json!([{"id":"monitor-1","type":"monitor","status":"running"}]),
    ] {
        let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
        let spool = dir.join("callbacks/launch");
        let first = queue(&mut worker, room, agent, "first task");
        worker.submit_ready().unwrap();
        record(
            &dir,
            Provider::ClaudeCode,
            claude_start("prompt-1", "first task"),
        );
        record(
            &dir,
            Provider::ClaudeCode,
            claude_stop("prompt-1", "First done", json!([])),
        );
        worker.consume_callbacks(agent, &spool).unwrap();
        worker
            .state
            .observe_status(agent, RuntimeStatus::Idle, 20)
            .unwrap();
        assert_eq!(
            worker.state.request(first).unwrap().phase,
            RequestPhase::Completed
        );

        // The shell finishes while the next request is pasted but not yet submitted.
        let second = queue(&mut worker, room, agent, "second task");
        worker.submit_ready().unwrap();
        // The fake transport leaves the submission uncertain; the turn adds no error.
        let submitted_error = worker.state.agent(agent).unwrap().actionable_error.clone();
        for value in claude_task_notification_turn("prompt-2", background.clone()) {
            record(&dir, Provider::ClaudeCode, value);
        }
        worker.consume_callbacks(agent, &spool).unwrap();
        assert_eq!(
            worker.state.agent(agent).unwrap().actionable_error,
            submitted_error
        );
        assert!(!worker.state.request(second).unwrap().trusted_start_bound);

        record(
            &dir,
            Provider::ClaudeCode,
            claude_start("prompt-3", "second task"),
        );
        record(
            &dir,
            Provider::ClaudeCode,
            claude_stop("prompt-3", "Second done", json!([])),
        );
        worker.consume_callbacks(agent, &spool).unwrap();
        worker
            .state
            .observe_status(agent, RuntimeStatus::Idle, 30)
            .unwrap();
        let second_settled = worker.state.request(second).unwrap();
        assert_eq!(second_settled.phase, RequestPhase::Completed);
        assert!(
            second_settled
                .reply()
                .is_some_and(|reply| !reply.text.trim().is_empty()),
            "{second_settled:?}"
        );
        assert!(second_settled.failure_reason.is_none());
        assert!(worker.state.room(room).unwrap().latest_replies.is_empty());

        // With nothing in flight, the user typing in the terminal is only activity.
        record(
            &dir,
            Provider::ClaudeCode,
            claude_start("prompt-4", "typed by the user"),
        );
        record(
            &dir,
            Provider::ClaudeCode,
            claude_stop("prompt-4", "Typed reply", json!([])),
        );
        worker.consume_callbacks(agent, &spool).unwrap();
        assert_eq!(worker.state.agent(agent).unwrap().actionable_error, None);
        assert_eq!(
            worker
                .state
                .request(second)
                .unwrap()
                .reply()
                .map(|reply| reply.text.as_str()),
            Some("Second done"),
            "an unrelated typed turn cannot replace the stored answer"
        );
        assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
        assert!(callbacks::records(&spool).unwrap().is_empty());
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn codex_native_question_answer_keeps_the_active_request_until_its_final() {
    // A native async question answer invokes UserPromptSubmit while the task
    // is still running; it does not supply a Stop for the original prompt.
    for answer_turn in ["original-turn", "answer-turn"] {
        let (mut worker, agent, room, dir, _) = fixture(Provider::Codex, vec![]);
        let spool = dir.join("callbacks/launch");
        let request = queue(&mut worker, room, agent, "finish the task");
        worker.submit_ready().unwrap();
        record(
            &dir,
            Provider::Codex,
            json!({
                "hook_event_name":"UserPromptSubmit", "session_id":"session",
                "turn_id":"original-turn", "prompt":"finish the task"
            }),
        );
        worker.consume_callbacks(agent, &spool).unwrap();
        worker
            .state
            .observe_status(agent, RuntimeStatus::Blocked, 10)
            .unwrap();
        record(
            &dir,
            Provider::Codex,
            json!({
                "hook_event_name":"UserPromptSubmit", "session_id":"session",
                "turn_id":answer_turn,
                "prompt":"<send_user_message_question_reply>\n[{\"answer\":\"Continue\"}]\n</send_user_message_question_reply>"
            }),
        );
        worker.consume_callbacks(agent, &spool).unwrap();
        assert!(
            worker
                .state
                .agent(agent)
                .unwrap()
                .actionable_error
                .is_none(),
            "answering a native question must not report an unbound callback"
        );
        assert_eq!(
            worker.state.agent(agent).unwrap().current_request,
            Some(request)
        );
        assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
        worker
            .state
            .observe_status(agent, RuntimeStatus::Working, 11)
            .unwrap();
        record(
            &dir,
            Provider::Codex,
            json!({
                "hook_event_name":"Stop", "session_id":"session",
                "turn_id":answer_turn, "last_assistant_message":"The task is finished"
            }),
        );
        worker.consume_callbacks(agent, &spool).unwrap();
        worker
            .state
            .observe_status(agent, RuntimeStatus::Idle, 12)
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
        assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
        assert!(callbacks::records(&spool).unwrap().is_empty());
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn saved_state_without_unrelated_turns_keeps_pending_reply_and_tracks_new_activity() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::Codex, vec![]);
    let spool = dir.join("callbacks/launch");
    let request = queue(&mut worker, room, agent, "finish the task");
    worker.submit_ready().unwrap();
    for value in [
        json!({"hook_event_name":"UserPromptSubmit", "session_id":"session", "turn_id":"original-turn", "prompt":"finish the task"}),
        json!({"hook_event_name":"Stop", "session_id":"session", "turn_id":"original-turn", "last_assistant_message":"The task is finished"}),
    ] {
        record(&dir, Provider::Codex, value);
    }
    worker.consume_callbacks(agent, &spool).unwrap();
    let mut document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("state.json")).unwrap()).unwrap();
    document["state"]
        .as_object_mut()
        .unwrap()
        .remove("unrelated_provider_turns");
    drop(worker);
    std::fs::write(
        dir.join("state.json"),
        serde_json::to_vec(&document).unwrap(),
    )
    .unwrap();
    let mut worker = reopen_saved(&dir);
    record(
        &dir,
        Provider::Codex,
        json!({
            "hook_event_name":"UserPromptSubmit", "session_id":"session",
            "turn_id":"typed-turn", "prompt":"a separate terminal instruction"
        }),
    );
    worker.consume_callbacks(agent, &spool).unwrap();
    drop(worker);
    let mut worker = reopen_saved(&dir);
    record(
        &dir,
        Provider::Codex,
        json!({
            "hook_event_name":"Stop", "session_id":"session", "turn_id":"typed-turn",
            "last_assistant_message":"The separate terminal reply"
        }),
    );
    worker.consume_callbacks(agent, &spool).unwrap();
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 12)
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
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    assert_eq!(worker.state.room(room).unwrap().unread_count, 0);
    assert!(callbacks::records(&spool).unwrap().is_empty());
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn text_typed_into_a_turn_the_agent_began_itself_binds_to_that_turn() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
    // A task notification starts a turn while the native status still reads idle.
    record(
        &dir,
        Provider::ClaudeCode,
        claude(
            "UserPromptSubmit",
            "own",
            json!({"prompt":"<task-notification>"}),
        ),
    );
    consume(&mut worker, agent, &dir);
    fresh_idle_poll(&mut worker, agent);
    let request = queue(&mut worker, room, agent, "Answer the dialog");
    worker.submit_ready().unwrap();
    assert_eq!(
        worker.state.agent(agent).unwrap().current_request,
        Some(request),
        "Claude accepts a follow-up without waiting for the own-turn grace"
    );
    // A second pass must not paste twice; the provider reports this turn's input.
    worker.submit_ready().unwrap();
    assert_eq!(
        worker.state.agent(agent).unwrap().current_request,
        Some(request)
    );
    record(
        &dir,
        Provider::ClaudeCode,
        claude(
            "UserPromptSubmit",
            "own",
            json!({"prompt":"Answer the dialog"}),
        ),
    );
    record(
        &dir,
        Provider::ClaudeCode,
        claude("Stop", "own", json!({"last_assistant_message":"Answered"})),
    );
    consume(&mut worker, agent, &dir);
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, io::now_ms())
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
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cursor_steered_generation_stop_settles_the_group_from_hook_text_when_idle() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::Cursor, vec![]);
    let first = queue(&mut worker, room, agent, "first message");
    worker.submit_ready().unwrap();
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"session","generation_id":"turn-1","prompt":"first message"}),
    );
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    let follow = queue(&mut worker, room, agent, "follow up");
    worker
        .state
        .observe_status(agent, RuntimeStatus::Working, 3)
        .unwrap();
    worker.submit_ready().unwrap();
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"session","generation_id":"turn-2","prompt":"follow up"}),
    );
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    let transcript = dir.join("cursor-session.jsonl");
    std::fs::write(
        &transcript,
        "{\"role\":\"user\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"follow up\"}]}}\n{\"role\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"unrelated\"}]}}\n",
    )
    .unwrap();
    let hook = "I'll search.The published docs still have no launch-time system prompt.";
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"stop","conversation_id":"session","generation_id":"turn-2","status":"completed"}),
    );
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"afterAgentResponse","conversation_id":"session","generation_id":"turn-2","text":hook,"transcript_path":transcript}),
    );
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 4)
        .unwrap();
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    assert_eq!(
        worker.state.request(first).unwrap().phase,
        RequestPhase::Completed
    );
    let follow_settled = worker.state.request(follow).unwrap();
    assert_eq!(follow_settled.phase, RequestPhase::Completed);
    assert!(
        follow_settled
            .reply()
            .is_some_and(|reply| !reply.text.trim().is_empty()),
        "{follow_settled:?}"
    );
    assert!(follow_settled.failure_reason.is_none());
    assert!(
        worker
            .state
            .request(first)
            .unwrap()
            .reply()
            .is_some_and(|reply| !reply.text.trim().is_empty()),
        "the lead keeps its own answer"
    );
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    assert!(!hook.is_empty());
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn cursor_background_task_notice_is_not_the_room_reply() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::Cursor, vec![]);
    let request = queue(&mut worker, room, agent, "real work");
    worker.submit_ready().unwrap();
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"session","generation_id":"turn-1","prompt":"real work"}),
    );
    let notice = "<timestamp>Wednesday, Oct 7, 2026, 8:30 PM (UTC+8)</timestamp>  <user_query>Briefly inform the user about the task result and perform any follow-up actions (if needed). If there's no follow-ups needed, don't explicitly say that.</user_query>";
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"beforeSubmitPrompt","conversation_id":"session","generation_id":"turn-bg","prompt":notice}),
    );
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"stop","conversation_id":"session","generation_id":"turn-bg","status":"completed"}),
    );
    record(
        &dir,
        Provider::Cursor,
        json!({"hook_event_name":"afterAgentResponse","conversation_id":"session","generation_id":"turn-bg","text":"The job finished."}),
    );
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, 3)
        .unwrap();
    worker
        .consume_callbacks(agent, &dir.join("callbacks/launch"))
        .unwrap();
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Active
    );
    assert!(worker.state.room(room).unwrap().latest_replies.is_empty());
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_paste_the_provider_never_showed_is_requeued_and_retried_after_a_pause() {
    let not_shown = || {
        Err(TransportError {
            timestamps: Default::default(),
            // Exactly what the API client reports: the server's message, no code.
            message: crate::protocol::api::AGENT_PROMPT_NOT_SHOWN_MESSAGE.into(),
            code: Some("agent_prompt_not_shown".into()),
            definitely_rejected: true,
        })
    };
    let (mut worker, agent, room, dir, calls) =
        fixture(Provider::ClaudeCode, vec![not_shown(), not_shown()]);
    let request = queue(&mut worker, room, agent, "look\n\"/tmp/shot.png\"");
    worker.submit_ready().unwrap();
    let prompts = |calls: &Arc<Mutex<Vec<&'static str>>>| {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|call| call.starts_with("agent.prompt"))
            .count()
    };
    assert_eq!(prompts(&calls), 1);
    let state = &worker.state;
    assert_eq!(state.request(request).unwrap().phase, RequestPhase::Queued);
    assert!(!state.request(request).unwrap().uncertain_outcome);
    assert_eq!(state.agent(agent).unwrap().current_request, None);
    assert_eq!(
        state.agent(agent).unwrap().delivery_rejection.as_deref(),
        Some("prompt_not_shown")
    );

    // Each attempt pastes and clears in the agent's pane: not on every tick.
    worker.submit_ready().unwrap();
    assert_eq!(prompts(&calls), 1);
    for at in worker.withdrawn_at.values_mut() {
        *at -= crate::messaging::coordinator::delivery::PROMPT_NOT_SHOWN_RETRY;
    }
    worker.submit_ready().unwrap();
    assert_eq!(prompts(&calls), 2);
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

fn aged_unconfirmed_submission(worker: &mut Worker, room: RoomId, agent: AgentId) -> RequestId {
    let sent = io::now_ms() - crate::messaging::model::DELIVERED_STALL_MS - 5_000;
    let mut state = worker.state.clone();
    state
        .observe_status(agent, RuntimeStatus::Working, sent - 1)
        .unwrap();
    state
        .observe_status(agent, RuntimeStatus::Idle, sent)
        .unwrap();
    state.set_draft_text(room, "finish the task").unwrap();
    state.set_draft_recipients(room, [agent]).unwrap();
    let request = state.submit_draft(room, sent).unwrap()[0];
    state.begin_submission(request, "launch", 0).unwrap();
    state
        .record_submission(
            request,
            SubmissionOutcome::Uncertain {
                message: "Submit outcome unknown; no automatic retry: timeout".into(),
            },
        )
        .unwrap();
    worker.save(state).unwrap();
    request
}

#[test]
fn unconfirmed_submission_with_spooled_final_is_completed_before_expiry() {
    // A delayed coordinator resumes with the provider's start and final already on disk.
    // Consuming those same records before the tick is the control for hook attribution.
    for consume_before_tick in [true, false] {
        let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
        let request = aged_unconfirmed_submission(&mut worker, room, agent);
        let mut info = native_info("pane", "claude", "session");
        info.interactive_ready = true;
        worker.transport = Box::new(FakeTransport {
            replies: vec![Ok(ResponseResult::AgentList { agents: vec![info] })].into(),
            calls: Arc::new(Mutex::new(Vec::new())),
            state_path: dir.join("state.json"),
        });
        record(
            &dir,
            Provider::ClaudeCode,
            claude_start("landed", "finish the task"),
        );
        record(
            &dir,
            Provider::ClaudeCode,
            claude_stop("landed", "Task finished", json!([])),
        );
        if consume_before_tick {
            consume(&mut worker, agent, &dir);
        }
        worker.tick().unwrap();
        let settled = worker.state.request(request).unwrap();
        let phase = settled.phase;
        let stored_reply = settled.reply().is_some();
        let room_reply = worker
            .state
            .room(room)
            .unwrap()
            .latest_replies
            .contains_key(&agent);
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(phase, RequestPhase::Completed,
            "matching hooks already in the spool must win over expiry; consume_before_tick={consume_before_tick}");
        assert!(
            stored_reply,
            "the captured final is stored: consume_before_tick={consume_before_tick}"
        );
        assert!(
            !room_reply,
            "replies never publish wake messages: consume_before_tick={consume_before_tick}"
        );
    }
}

#[test]
fn unconfirmed_submission_uses_the_current_working_poll_before_expiry() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
    let request = aged_unconfirmed_submission(&mut worker, room, agent);
    let mut info = native_info("pane", "claude", "session");
    info.interactive_ready = true;
    info.agent_status = schema::AgentStatus::Working;
    worker.transport = Box::new(FakeTransport {
        replies: vec![Ok(ResponseResult::AgentList { agents: vec![info] })].into(),
        calls: Arc::new(Mutex::new(Vec::new())),
        state_path: dir.join("state.json"),
    });
    worker.tick().unwrap();
    let phase = worker.state.request(request).unwrap().phase;
    let status = worker.state.agent(agent).unwrap().status;
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(status, RuntimeStatus::Working);
    assert_eq!(phase, RequestPhase::Submitting,
        "a current Working poll must protect the unconfirmed write from a preceding Idle observation");
}

#[test]
fn unconfirmed_submission_survives_failed_native_poll() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
    let request = aged_unconfirmed_submission(&mut worker, room, agent);
    worker.transport = Box::new(FakeTransport {
        replies: vec![Err(TransportError {
            timestamps: Default::default(),
            message: "native poll failed".into(),
            code: Some("timeout".into()),
            definitely_rejected: false,
        })]
        .into(),
        calls: Arc::new(Mutex::new(Vec::new())),
        state_path: dir.join("state.json"),
    });
    worker.tick().unwrap();
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Submitting
    );
    assert_eq!(
        worker.state.agent(agent).unwrap().current_request,
        Some(request)
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unconfirmed_submission_survives_failed_callback_reconciliation() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::ClaudeCode, vec![]);
    let request = aged_unconfirmed_submission(&mut worker, room, agent);
    let mut info = native_info("pane", "claude", "session");
    info.interactive_ready = true;
    worker.transport = Box::new(FakeTransport {
        replies: vec![Ok(ResponseResult::AgentList { agents: vec![info] })].into(),
        calls: Arc::new(Mutex::new(Vec::new())),
        state_path: dir.join("state.json"),
    });
    std::fs::rename(
        dir.join("callbacks/launch"),
        dir.join("callbacks/launch.saved"),
    )
    .unwrap();
    std::fs::write(
        dir.join("callbacks/launch"),
        b"not a readable spool directory",
    )
    .unwrap();
    assert!(worker.tick().is_err());
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Submitting
    );
    assert_eq!(
        worker.state.agent(agent).unwrap().current_request,
        Some(request)
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn message_status_retains_native_withdrawal_detail_after_uncertain_settlement() {
    let detail = "The draft was left because it was edited. Inspect the composer before resending.";
    let (mut worker, agent, room, dir, _) = fixture(
        Provider::ClaudeCode,
        vec![Err(TransportError {
            timestamps: Default::default(),
            message: detail.into(),
            code: Some("timeout".into()),
            definitely_rejected: false,
        })],
    );
    fresh_idle_poll(&mut worker, agent);
    let request = queue(&mut worker, room, agent, "brief");
    worker.submit_ready().unwrap();
    let message = worker.state.request(request).unwrap().prompt.id;
    let bound = worker
        .state
        .request(request)
        .unwrap()
        .progress_at_ms
        .unwrap()
        + crate::messaging::model::DELIVERED_STALL_MS;
    worker.expire_unconfirmed_submissions(bound).unwrap();
    let status = worker.control_message_at(message, bound).unwrap();
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        status["requests"][0]["detail"]
            .as_str()
            .is_some_and(|value| value.contains(detail)),
        "{status}"
    );
}

#[test]
fn grok_cleared_after_an_idle_turn_keeps_its_fresh_session_available() {
    let (mut worker, agent, _room, dir, _) = fixture(Provider::Grok, vec![]);
    // A finished turn's gate and the session's idle ping, with no Bus request open.
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"stop","sessionId":"session","promptId":"own-turn","reason":"end_turn"}),
    );
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"notification","notificationType":"idle_prompt","sessionId":"session"}),
    );
    consume(&mut worker, agent, &dir);
    worker.state.begin_session_reset(agent).unwrap();
    worker.save(worker.state.clone()).unwrap();
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"session_start","sessionId":"fresh","source":"new"}),
    );
    for _ in 0..3 {
        consume(&mut worker, agent, &dir);
    }
    let cleared = agent_of(&worker, agent);
    assert_eq!(
        cleared.runtime_identity.session_id.as_deref(),
        Some("fresh")
    );
    assert_ne!(
        cleared.status,
        RuntimeStatus::Unavailable,
        "{:?}",
        cleared.actionable_error
    );
    assert_eq!(cleared.actionable_error, None);
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grok_reset_retires_known_old_observations_after_reopen_but_rejects_foreign_sessions() {
    let (mut worker, agent, _room, dir, _) = fixture(Provider::Grok, vec![]);
    worker.state.begin_session_reset(agent).unwrap();
    worker.save(worker.state.clone()).unwrap();
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"session_start","sessionId":"fresh","source":"new"}),
    );
    for _ in 0..2 {
        consume(&mut worker, agent, &dir);
    }
    drop(worker);
    let mut worker = reopen_saved(&dir);
    // Opening intentionally invalidates cached Idle; model the fresh poll.
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, io::now_ms())
        .unwrap();
    for value in [
        json!({"hookEventName":"stop","sessionId":"session","promptId":"old","reason":"end_turn"}),
        json!({"hookEventName":"notification","notificationType":"idle_prompt","sessionId":"session"}),
        json!({"hookEventName":"session_start","sessionId":"session","source":"new"}),
        json!({"hookEventName":"user_prompt_submit","sessionId":"session","promptId":"old","prompt":"old"}),
        json!({"hookEventName":"stop_cancelled","sessionId":"session","promptId":"old","reason":"cancelled"}),
        json!({"hookEventName":"stop_failure","sessionId":"session","promptId":"old","error":"server_error"}),
    ] {
        record(&dir, Provider::Grok, value);
    }
    consume(&mut worker, agent, &dir);
    assert_ne!(
        agent_of(&worker, agent).status,
        RuntimeStatus::Unavailable,
        "{:?}",
        agent_of(&worker, agent)
    );
    assert!(
        crate::agents::providers::spool::records(&dir.join("callbacks/launch"))
            .unwrap()
            .is_empty()
    );
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"stop","sessionId":"foreign","promptId":"other","reason":"end_turn"}),
    );
    consume(&mut worker, agent, &dir);
    assert_eq!(agent_of(&worker, agent).status, RuntimeStatus::Unavailable);
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grok_owned_pending_stop_survives_until_cancel_or_failure_without_publishing_success() {
    for event in ["stop_cancelled", "stop_failure"] {
        let (mut worker, agent, room, dir, _) = fixture(Provider::Grok, vec![]);
        let request = queue(&mut worker, room, agent, "PRIVATE_PROMPT");
        worker.submit_ready().unwrap();
        record(
            &dir,
            Provider::Grok,
            json!({"hookEventName":"user_prompt_submit","sessionId":"session","promptId":"turn","prompt":"PRIVATE_PROMPT"}),
        );
        record(
            &dir,
            Provider::Grok,
            json!({"hookEventName":"stop","sessionId":"session","promptId":"turn","reason":"end_turn","lastAssistantMessage":"PRIVATE_REPLY"}),
        );
        consume(&mut worker, agent, &dir);
        assert!(worker.state.request(request).unwrap().trusted_start_bound);
        assert_ne!(
            worker.state.request(request).unwrap().phase,
            RequestPhase::Completed
        );
        assert_eq!(
            crate::agents::providers::spool::records(&dir.join("callbacks/launch"))
                .unwrap()
                .len(),
            1
        );
        record(
            &dir,
            Provider::Grok,
            json!({"hookEventName":event,"sessionId":"session","promptId":"turn","reason":"user_interrupt","error":"server_error"}),
        );
        consume(&mut worker, agent, &dir);
        if event == "stop_cancelled" {
            assert_eq!(
                worker.state.request(request).unwrap().phase,
                RequestPhase::Abandoned
            );
        } else {
            assert!(!worker.state.request(request).unwrap().settled());
            assert!(agent_of(&worker, agent).provider_retry.is_some());
            assert_eq!(
                agent_of(&worker, agent).shown_status(),
                RuntimeStatus::Working
            );
        }
        assert!(worker
            .state
            .request(request)
            .unwrap()
            .pending_final
            .is_none());
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn grok_completion_deferrals_and_retry_expiry_are_diagnosable_without_message_contents() {
    let capture = crate::utils::logging::test_capture::Capture::default();
    capture.run(|| {
        let (mut worker, agent, room, dir, _) = fixture(Provider::Grok, vec![]);
        let request = queue(&mut worker, room, agent, "PRIVATE_PROMPT");
        worker.submit_ready().unwrap();
        record(&dir, Provider::Grok, json!({"hookEventName":"user_prompt_submit","sessionId":"session","promptId":"turn","prompt":"PRIVATE_PROMPT"}));
        consume(&mut worker, agent, &dir);
        worker.state.observe_status(agent, RuntimeStatus::Working, io::now_ms()).unwrap();
        record(&dir, Provider::Grok, json!({"hookEventName":"stop","sessionId":"session","promptId":"turn","reason":"end_turn","lastAssistantMessage":"PRIVATE_REPLY"}));
        consume(&mut worker, agent, &dir);
        worker.state.observe_status(agent, RuntimeStatus::Idle, io::now_ms()).unwrap();
        consume(&mut worker, agent, &dir);
        consume(&mut worker, agent, &dir);
        let spool = dir.join("callbacks/launch");
        let pending = callbacks::records(&spool).unwrap();
        assert_eq!(pending.len(), 1, "owned same-session proof remains pending");
        let marker = pending[0].0.with_extension("grok-retry");
        std::fs::write(&marker, br#"{"attempts":8,"next_at":0}"#).unwrap();
        consume(&mut worker, agent, &dir);
        assert!(callbacks::records(&spool).unwrap().is_empty());
        assert!(!marker.exists(), "retired observations must remove their sidecars");
        assert_ne!(worker.state.request(request).unwrap().phase, RequestPhase::Completed);
        let logs = capture.text();
        for reason in ["grok_not_idle", "grok_candidate", "grok_native_record_pending", "grok_attestation_pending", "grok_retry_not_due", "grok_retry_budget_exhausted"] {
            assert!(logs.contains(reason), "missing {reason}: {logs}");
        }
        assert!(!logs.contains("PRIVATE_PROMPT") && !logs.contains("PRIVATE_REPLY"), "{logs}");
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn grok_1070_native_final_settles_the_exact_bus_request() {
    let (mut worker, agent, room, dir, _) = fixture(Provider::Grok, vec![]);
    let mut state = worker.state.clone();
    state
        .set_agent_runtime_identity(
            agent,
            AgentRuntimeIdentity {
                launch_id: Some("launch".into()),
                terminal_id: Some("terminal".into()),
                pane_id: Some("pane".into()),
                session_id: Some("session-submit-stop".into()),
            },
        )
        .unwrap();
    worker.save(state).unwrap();
    let prompt = "Reply exactly SUBMIT_HOOK_OK. Do not use tools.";
    let request = queue(&mut worker, room, agent, prompt);
    worker.submit_ready().unwrap();
    let native_dir = dir.join("native/session-submit-stop");
    std::fs::create_dir_all(&native_dir).unwrap();
    let transcript = native_dir.join("updates.jsonl");
    std::fs::write(
        &transcript,
        include_str!(
            "../../../agents/providers/grok/tests/fixtures/native-1.0.70/submit-stop.jsonl"
        ),
    )
    .unwrap();
    let mut hooks: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "../../../agents/providers/grok/tests/fixtures/native-1.0.70/submit-stop-hooks.json"
    ))
    .unwrap();
    record(&dir, Provider::Grok, hooks.remove(0));
    consume(&mut worker, agent, &dir);
    assert!(worker.state.request(request).unwrap().trusted_start_bound);
    worker
        .state
        .observe_status(agent, RuntimeStatus::Working, io::now_ms())
        .unwrap();
    let mut stop = hooks.remove(0);
    stop["transcriptPath"] = json!(transcript);
    record(&dir, Provider::Grok, stop);
    consume(&mut worker, agent, &dir);
    assert_ne!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Completed
    );
    worker
        .state
        .observe_status(agent, RuntimeStatus::Idle, io::now_ms())
        .unwrap();
    consume(&mut worker, agent, &dir);
    let settled = worker.state.request(request).unwrap();
    assert_eq!(settled.phase, RequestPhase::Completed);
    assert!(
        settled
            .reply()
            .is_some_and(|reply| !reply.text.trim().is_empty()),
        "{settled:?}"
    );
    assert!(settled.failure_reason.is_none());
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn grok_superseded_failure_does_not_poison_rebound_session() {
    let (mut worker, agent, _room, dir, _) = fixture(Provider::Grok, vec![]);
    worker.state.begin_session_reset(agent).unwrap();
    worker.save(worker.state.clone()).unwrap();
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"session_start","sessionId":"fresh","source":"new"}),
    );
    for _ in 0..2 {
        consume(&mut worker, agent, &dir);
    }
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"stop_cancelled","sessionId":"session","promptId":"old","reason":"cancelled"}),
    );
    consume(&mut worker, agent, &dir);
    assert_ne!(
        agent_of(&worker, agent).status,
        RuntimeStatus::Unavailable,
        "{:?}",
        agent_of(&worker, agent).actionable_error
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn delivery_latency_excludes_idle_dialog_wait() {
    let (mut ready, ready_agent, ready_room, ready_dir, _) = fixture(Provider::Codex, vec![]);
    let ready_response = ready
        .control_send(&json!({
            "room": ready_room.0.to_string(),
            "to": [ready_agent.0.to_string()],
            "text": "the agent can take this now"
        }))
        .unwrap();
    let ready_request = RequestId(ready_response["request_ids"][0].as_u64().unwrap());
    assert!(
        ready
            .state
            .request(ready_request)
            .unwrap()
            .latency
            .ready_at_enqueue,
        "an idle agent with no dialog is ready at enqueue"
    );
    drop(ready);
    std::fs::remove_dir_all(ready_dir).unwrap();

    let (mut worker, agent, room, dir, calls) =
        fixture(Provider::Codex, vec![composer_available()]);
    // A developer message would interrupt the blocked turn; this test needs a
    // request that waits behind the dialog, which only an agent may ask for.
    let mut state = worker.state.clone();
    let sender = state
        .create_agent(room, "sender", Provider::Codex, dir.clone(), None)
        .unwrap();
    worker.save(state).unwrap();
    worker
        .state
        .observe_dialog(agent, true, io::now_ms())
        .unwrap();
    assert_eq!(
        worker.state.agent(agent).unwrap().shown_status(),
        RuntimeStatus::Blocked
    );
    let response = worker
        .control_send(&json!({
            "room": room.0.to_string(),
            "to": [agent.0.to_string()],
            "as": sender.0.to_string(),
            "text": "measure only Bus overhead"
        }))
        .unwrap();
    let request = RequestId(response["request_ids"][0].as_u64().unwrap());

    worker.submit_ready().unwrap();
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Queued
    );
    worker
        .state
        .observe_dialog(agent, false, io::now_ms())
        .unwrap();
    worker.submit_ready().unwrap();
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Active
    );
    assert_eq!(calls.lock().unwrap().len(), 1);

    let latency = worker.state.request(request).unwrap().latency.clone();
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        !latency.ready_at_enqueue,
        "a visible dialog is not ready at enqueue: {latency:?}"
    );
    assert!(
        latency.agent_waited,
        "the delivery that waited out the dialog records that wait: {latency:?}"
    );
}

#[test]
fn stale_delivery_wait_does_not_mark_the_request_that_is_sent() {
    let (mut worker, agent, room, dir, calls) =
        fixture(Provider::Codex, vec![composer_available()]);
    let mut state = worker.state.clone();
    let sender = state
        .create_agent(room, "sender", Provider::Codex, dir.clone(), None)
        .unwrap();
    worker.save(state).unwrap();
    worker
        .state
        .observe_dialog(agent, true, io::now_ms())
        .unwrap();
    let response = worker
        .control_send(&json!({
            "room": room.0.to_string(),
            "to": [agent.0.to_string()],
            "as": sender.0.to_string(),
            "text": "this request never waited"
        }))
        .unwrap();
    let request = RequestId(response["request_ids"][0].as_u64().unwrap());
    worker.submit_ready().unwrap();
    assert!(calls.lock().unwrap().is_empty());
    worker
        .delivery_waits
        .insert(agent, (RequestId(request.0 + 100), "agent_dialog"));
    worker
        .state
        .observe_dialog(agent, false, io::now_ms())
        .unwrap();
    worker.submit_ready().unwrap();
    assert_eq!(
        worker.state.request(request).unwrap().phase,
        RequestPhase::Active
    );
    assert!(
        !worker.state.request(request).unwrap().latency.agent_waited,
        "a stale wait for another request must not mark the one that was sent"
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

struct NativeStampProbe {
    state_path: PathBuf,
    during_request: Arc<Mutex<Option<u64>>>,
    reject: bool,
}

impl Transport for NativeStampProbe {
    fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
        let (Method::AgentPromptIfIdle(_) | Method::AgentPromptIfIdleAtGeneration(_)) = &method
        else {
            panic!("unexpected call during native stamp probe: {method:?}");
        };
        let loaded = JsonStore::new(self.state_path.clone())
            .load()
            .unwrap()
            .unwrap();
        *self.during_request.lock().unwrap() = loaded
            .requests()
            .find_map(|request| request.latency.native_requested_at_ms);
        if self.reject {
            return Err(TransportError {
                timestamps: Default::default(),
                message: "prompt was not shown".into(),
                code: Some(crate::protocol::api::AGENT_PROMPT_NOT_SHOWN.into()),
                definitely_rejected: true,
            });
        }
        Ok(ResponseResult::AgentPrompted {
            agent: native_info("pane", "codex", "session"),
            timestamps: Default::default(),
            discarded_aborted_payload: false,
        })
    }
}

fn deliver_with_stamp_probe(reject: bool) -> (Option<u64>, RequestPhase, Option<u64>) {
    let during = Arc::new(Mutex::new(None));
    let (mut worker, agent, room, dir, _) = fixture(Provider::Codex, vec![]);
    worker.transport = Box::new(NativeStampProbe {
        state_path: dir.join("state.json"),
        during_request: Arc::clone(&during),
        reject,
    });
    let response = worker
        .control_send(&json!({
            "room": room.0.to_string(),
            "to": [agent.0.to_string()],
            "text": "stamp before native input"
        }))
        .unwrap();
    let request = RequestId(response["request_ids"][0].as_u64().unwrap());
    worker.submit_ready().unwrap();
    let phase = worker.state.request(request).unwrap().phase;
    let after = worker
        .state
        .request(request)
        .unwrap()
        .latency
        .native_requested_at_ms;
    let durable = JsonStore::new(dir.join("state.json"))
        .load()
        .unwrap()
        .unwrap();
    assert_eq!(
        durable
            .request(request)
            .unwrap()
            .latency
            .native_requested_at_ms,
        after,
        "the outcome must preserve or clear the stamp durably"
    );
    let during = *during.lock().unwrap();
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
    (during, phase, after)
}

#[test]
fn native_requested_is_durable_before_the_transport_and_preserved_after_confirmation() {
    let (during, phase, after) = deliver_with_stamp_probe(false);
    assert_eq!(phase, RequestPhase::Active);
    assert!(
        during.is_some(),
        "native I/O must start with a durable request stamp"
    );
    assert_eq!(
        after, during,
        "confirmation must preserve the pre-call boundary"
    );
}

fn dispatch_stamps_of(
    worker: &Worker,
    request: RequestId,
) -> (
    u64,
    crate::messaging::model::DispatchTimestamps,
    Option<u64>,
) {
    let latency = &worker.state.request(request).unwrap().latency;
    (
        latency.picked_at_ms.unwrap_or(0),
        latency.dispatch,
        latency.native_requested_at_ms,
    )
}

#[test]
fn delivery_records_every_dispatch_subphase() {
    let (mut worker, agent, room, dir, calls) =
        fixture(Provider::Codex, vec![composer_available()]);
    let response = worker
        .control_send(&json!({
            "room": room.0.to_string(),
            "to": [agent.0.to_string()],
            "text": "measure dispatch"
        }))
        .unwrap();
    let request = RequestId(response["request_ids"][0].as_u64().unwrap());
    worker.submit_ready().unwrap();
    let (picked, marks, native) = dispatch_stamps_of(&worker, request);
    let native = native.expect("native request stamp");
    let stamps = [
        marks.started_at_ms.expect("started"),
        marks.render_at_ms.expect("render"),
        marks.boundary_at_ms.expect("boundary"),
        picked,
        marks.notice_at_ms.expect("notice"),
        native,
        marks.save_at_ms.expect("save"),
        marks.diagnostics_at_ms.expect("diagnostics"),
        marks.method_at_ms.expect("method"),
    ];
    assert!(
        stamps.windows(2).all(|pair| pair[0] <= pair[1]),
        "dispatch stamps must be ordered: {stamps:?}"
    );
    assert!(stamps.iter().all(|stamp| *stamp > 1_000_000));
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .any(|call| call.contains("prompt")),
        "the native submit is the last dispatch step"
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn delivery_failing_before_submit_leaves_later_dispatch_marks_unset() {
    let (mut worker, agent, room, dir, calls) =
        fixture(Provider::Codex, vec![composer_available()]);
    let response = worker
        .control_send(&json!({
            "room": room.0.to_string(),
            "to": [agent.0.to_string()],
            "text": "fail before submit"
        }))
        .unwrap();
    let request = RequestId(response["request_ids"][0].as_u64().unwrap());
    let sequence = dir.join("callbacks/launch/sequence");
    if sequence.is_file() {
        std::fs::remove_file(&sequence).unwrap();
    }
    std::fs::create_dir(&sequence).expect("sequence path must be a directory so boundary fails");
    let error = worker
        .submit_ready()
        .expect_err("boundary must fail before submit");
    assert!(!error.is_empty());
    let (_picked, marks, native) = dispatch_stamps_of(&worker, request);
    assert!(marks.render_at_ms.is_some());
    assert_ne!(marks.render_at_ms, Some(0));
    assert_eq!(marks.boundary_at_ms, None);
    assert_eq!(marks.notice_at_ms, None);
    assert_eq!(marks.save_at_ms, None);
    assert_eq!(marks.diagnostics_at_ms, None);
    assert_eq!(marks.method_at_ms, None);
    assert_eq!(native, None);
    assert!(
        calls
            .lock()
            .unwrap()
            .iter()
            .all(|call| !call.contains("prompt")),
        "a failure before submit must not call the native method"
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejected_native_attempt_does_not_keep_the_request_stamp() {
    let (during, phase, after) = deliver_with_stamp_probe(true);
    assert_eq!(phase, RequestPhase::Queued);
    assert!(
        during.is_some(),
        "even a rejected call crosses the pre-call boundary"
    );
    assert_eq!(
        after, None,
        "a rejected attempt clears native_requested before the outcome save"
    );
}

#[test]
fn grok_resume_of_superseded_session_is_not_silently_retired() {
    // Grok 1.0.70 `/resume <id>` reloads a session in place and reports
    // session_start source=load. After a Bus clear (session -> fresh), resuming
    // the old session moves the pane off the session Bus follows.
    let (mut worker, agent, _room, dir, _) = fixture(Provider::Grok, vec![]);
    worker.state.begin_session_reset(agent).unwrap();
    worker.save(worker.state.clone()).unwrap();
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"session_start","sessionId":"fresh","source":"new"}),
    );
    for _ in 0..2 {
        consume(&mut worker, agent, &dir);
    }
    assert_eq!(
        agent_of(&worker, agent)
            .runtime_identity
            .session_id
            .as_deref(),
        Some("fresh")
    );
    record(
        &dir,
        Provider::Grok,
        json!({"hookEventName":"session_start","sessionId":"session","source":"load"}),
    );
    consume(&mut worker, agent, &dir);
    let state = agent_of(&worker, agent);
    assert!(
        state.status == RuntimeStatus::Unavailable
            || state.runtime_identity.session_id.as_deref() == Some("session"),
        "pane resumed the superseded session but Bus still follows {:?} with status {:?}",
        state.runtime_identity.session_id,
        state.status
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}
