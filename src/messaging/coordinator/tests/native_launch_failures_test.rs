use super::launch_metrics_tests::{ledger, seed_launch};
use super::*;
use crate::messaging::model::LaunchOutcome;
use crate::messaging::storage::state_store::SaveStage;
use std::time::Instant;

#[test]
fn launch_metrics_definite_start_rejection_keeps_its_exact_cause() {
    for code in [Some("command_failed"), None] {
        let (mut worker, agent, _, dir, _) = fixture(Provider::Codex, vec![]);
        seed_launch(&mut worker, agent, u64::MAX);
        worker
            .watch_agent_startup(agent, vec!["codex".into()])
            .unwrap();
        let result = worker.record_failed_agent_start(
            agent,
            vec![],
            Err(TransportError {
                timestamps: Default::default(),
                code: code.map(str::to_owned),
                message: "launch rejected".into(),
                definitely_rejected: true,
            }),
        );
        assert!(result.is_err());
        let saved = ledger(&worker);
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(saved["1"]["outcome"], "failed");
        assert_eq!(saved["1"]["cause"], serde_json::to_value(code).unwrap());
    }
}
#[test]
fn launch_metrics_unknown_start_response_and_recoverable_shell_wait_stay_pending() {
    for (code, rejected) in [
        ("transport_timeout", false),
        ("agent_shell_waiting", true),
        ("agent_shell_starting", true),
    ] {
        let (mut worker, agent, _, dir, calls) = fixture(Provider::Codex, vec![]);
        seed_launch(&mut worker, agent, u64::MAX);
        worker
            .watch_agent_startup(agent, vec!["codex".into()])
            .unwrap();
        let result = worker.record_failed_agent_start(
            agent,
            vec![],
            Err(TransportError {
                timestamps: Default::default(),
                code: Some(code.into()),
                message: "requires inspection".into(),
                definitely_rejected: rejected,
            }),
        );
        assert!(result.is_err());
        let saved = ledger(&worker);
        let invoked = calls.lock().unwrap().clone();
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(saved["1"]["outcome"], "pending", "{code}");
        assert!(!invoked.iter().any(|m| m.starts_with("agent.start")));
    }
}
struct RejectTerminal {
    state_path: PathBuf,
    code: Option<&'static str>,
}
impl Transport for RejectTerminal {
    fn request(&mut self, method: Method) -> Result<ResponseResult, TransportError> {
        if matches!(method, Method::TabCreate(_)) {
            let saved = JsonStore::new(self.state_path.clone())
                .load()
                .unwrap()
                .unwrap();
            let attempt = saved
                .launch_attempts()
                .next()
                .expect("attempt durable before terminal creation");
            assert_eq!(
                attempt.outcome,
                crate::messaging::model::LaunchOutcome::Pending
            );
            assert!(attempt.agent_id.is_some());
            assert!(attempt.launch_id.is_some());
            assert!(attempt.terminal_id.is_none());
            return Err(TransportError {
                timestamps: Default::default(),
                code: self.code.map(str::to_owned),
                message: "terminal rejected".into(),
                definitely_rejected: true,
            });
        }
        Err(TransportError {
            timestamps: Default::default(),
            code: None,
            message: "no diagnostic native screen".into(),
            definitely_rejected: false,
        })
    }
}
#[test]
fn launch_metrics_terminal_rejection_is_durable_and_retains_the_native_cause() {
    let _providers = provider_binaries();
    for code in [Some("unsupported_shell"), None] {
        let (mut worker, previous, room, dir, _) = fixture(Provider::Codex, vec![]);
        let mut state = worker.state.clone();
        state.delete_agent(previous, 0).unwrap();
        worker.save(state).unwrap();
        worker.transport = Box::new(RejectTerminal {
            state_path: dir.join("state.json"),
            code,
        });
        let result = worker.add_agent(
            AddAgent {
                room,
                name: "terminal-rejected".into(),
                provider: Provider::Codex,
                cwd: dir.to_string_lossy().into(),
                extra_args: String::new(),
                consent_project_hooks: true,
            },
            None,
            &mpsc::channel().0,
        );
        assert!(result.is_err());
        let saved = ledger(&worker);
        drop(worker);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(saved["1"]["outcome"], "failed");
        assert_eq!(
            saved["1"]["cause"],
            code.unwrap_or("terminal_creation_failed")
        );
    }
}

#[test]
fn post_roster_launch_failure_emits_agent_launch_failed_and_pre_roster_failure_does_not() {
    let _providers = provider_binaries();
    let (mut worker, previous, room, dir, _) = fixture(Provider::Codex, vec![]);
    let mut state = worker.state.clone();
    state.delete_agent(previous, 0).unwrap();
    worker.save(state).unwrap();
    worker.transport = Box::new(RejectTerminal {
        state_path: dir.join("state.json"),
        code: Some("unsupported_shell"),
    });

    let (tx, rx) = mpsc::channel();
    worker.active_command_id = 42;
    let result = worker.add_agent(
        AddAgent {
            room,
            name: "post-roster-event".into(),
            provider: Provider::Codex,
            cwd: dir.to_string_lossy().into(),
            extra_args: String::new(),
            consent_project_hooks: true,
        },
        None,
        &tx,
    );
    assert!(result.is_err());
    let persisted = worker
        .state
        .agents()
        .find(|agent| agent.name == "post-roster-event")
        .expect("roster entry persisted before TabCreate")
        .id;
    let events: Vec<_> = rx.try_iter().collect();
    assert!(
        events.iter().any(|event| matches!(
            event,
            BusEvent::AgentLaunchFailed {
                agent,
                command_id: 42
            } if *agent == persisted
        )),
        "expected AgentLaunchFailed for persisted agent {persisted:?}: {events:?}"
    );

    let (tx, rx) = mpsc::channel();
    worker.active_command_id = 43;
    let pre_roster = worker.add_agent(
        AddAgent {
            room,
            name: "pre-roster-event".into(),
            provider: Provider::Codex,
            cwd: dir.join("does-not-exist").to_string_lossy().into(),
            extra_args: String::new(),
            consent_project_hooks: true,
        },
        None,
        &tx,
    );
    assert!(pre_roster.is_err());
    let events: Vec<_> = rx.try_iter().collect();
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, BusEvent::AgentLaunchFailed { .. })),
        "pre-roster failure must not emit AgentLaunchFailed: {events:?}"
    );

    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}
#[test]
fn launch_metrics_failed_initial_save_prevents_preparation_and_native_input() {
    let _providers = provider_binaries();
    let (mut worker, _, room, dir, calls) = fixture(Provider::Codex, vec![]);
    std::fs::remove_file(dir.join("state.json")).unwrap();
    std::fs::create_dir(dir.join("state.json")).unwrap();
    let capture = crate::utils::logging::test_capture::Capture::default();
    let mut outcome = None;
    capture.run(|| {
        outcome = Some(worker.add_agent(
            AddAgent {
                room,
                name: "no-save".into(),
                provider: Provider::Codex,
                cwd: dir.to_string_lossy().into(),
                extra_args: String::new(),
                consent_project_hooks: true,
            },
            None,
            &mpsc::channel().0,
        ))
    });
    let result = outcome.unwrap();
    assert!(
        !capture.text().contains("bus.agent.launch_outcome"),
        "{}",
        capture.text()
    );
    assert!(
        result.as_ref().is_err_and(|e| e.contains("Storage paused")),
        "{result:?}"
    );
    assert!(calls.lock().unwrap().is_empty());
    assert!(
        !dir.join(".codex").exists(),
        "preparation ran before the durable attempt save"
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn launch_metrics_unsubmitted_recovery_preparation_failure_settles_a_failed_attempt() {
    let (mut worker, agent, _, dir, calls) = fixture(Provider::Kimi, vec![]);
    seed_launch(&mut worker, agent, u64::MAX);
    let saved_agent = worker.state.agent(agent).unwrap().clone();
    assert_eq!(saved_agent.launch_attempt_id, Some(1));
    let result = worker.retry_unsubmitted_agent_start(&saved_agent, vec![], Ok(()));
    assert!(
        result
            .as_ref()
            .is_err_and(|error| { error.contains("Bus resume capture configuration is missing") }),
        "{result:?}"
    );
    assert!(calls.lock().unwrap().is_empty());
    let saved = ledger(&worker);
    let current = worker.state.agent(agent).unwrap().clone();
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(current.launch_attempt_id, Some(1), "{saved}");
    assert_eq!(saved["1"]["outcome"], "pending", "{saved}");
    assert!(saved["1"]["cause"].is_null(), "{saved}");
    assert_eq!(saved["2"]["kind"], "recovery");
    assert_eq!(saved["2"]["outcome"], "failed");
    assert_eq!(saved["2"]["cause"], "resume_preparation_failed");
    assert!(saved["2"]["agent_id"].is_null(), "{saved}");
    assert!(current.startup.is_none());
}

#[test]
fn launch_metrics_storage_recovery_logs_the_persisted_outcome() {
    let (mut worker, agent, _, dir, _) = fixture(Provider::Codex, vec![]);
    seed_launch(&mut worker, agent, u64::MAX);
    let mut state = worker.state.clone();
    super::super::launch_metrics::settle_current(
        &mut state,
        agent,
        LaunchOutcome::Failed,
        Some("command_failed"),
        2,
    );
    worker.store.fail_once_at(SaveStage::TempSync);
    assert!(worker.save(state.clone()).is_err());
    // Production save drops this state when the write fails. The assignment
    // only reconstructs the memory shape the recovery log is supposed to see.
    worker.state = state;
    let capture = crate::utils::logging::test_capture::Capture::default();
    let (events, _) = mpsc::channel();
    capture.run(|| {
        worker.retry_storage(Instant::now() + Duration::from_secs(2), &events);
    });
    let text = capture.text();
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        text.contains("bus.agent.launch_outcome") && text.contains("attempt_id=1"),
        "{text}"
    );
}
