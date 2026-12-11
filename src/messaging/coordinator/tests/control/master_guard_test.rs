use super::*;

fn add(worker: &mut Worker, room: RoomId, dir: &std::path::Path, name: &str) -> AgentId {
    worker
        .state
        .create_agent(room, name, Provider::ClaudeCode, dir.into(), None)
        .unwrap()
}

fn refuse_worker(room_selector: &str, recipient: &str) {
    let (mut worker, home, sender, dir) = fixture();
    worker.state.rename_room(home, "app room name").unwrap();
    let master = worker.state.master_room().unwrap().id;
    let orch = add(&mut worker, master, &dir, "orch");
    worker.state.bind_orchestrator(orch, home).unwrap();
    worker.save(worker.state.clone()).unwrap();
    let before = worker.state.clone();
    let sent = call(
        &mut worker,
        "master-refused",
        "message.send",
        json!({"room":room_selector,"as":sender.0.to_string(),"to":[recipient],"text":"worker progress"}),
    );
    // Check the whole state and persisted journal before the error assertions:
    // even a refusal with the right wording must create no history or delivery.
    assert_eq!(worker.state, before, "refused send changed domain state");
    assert_eq!(worker.store.load().unwrap().unwrap(), before);
    worker.submit_ready().unwrap(); // NoTransport panics if anything is delivered.
    let history = call(
        &mut worker,
        "master-history",
        "room.history",
        json!({"room":"master"}),
    );
    assert_eq!(history.result["messages"], json!([]));
    assert!(!sent.ok, "{sent:?}");
    let error = sent.error.unwrap();
    assert_eq!(error.code, "master_reserved");
    assert_eq!(
        error.message,
        format!("MASTER (room 0) is reserved for orchestrators and the developer. Send from your own room instead: --room {} (app room name).", home.0)
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn master_guard_worker_to_room_zero_is_refused_without_history_or_delivery() {
    refuse_worker("0", "orch");
}

#[test]
fn master_guard_worker_to_master_alias_is_refused_without_history_or_delivery() {
    for selector in ["master", "MASTER", "MaStEr"] {
        refuse_worker(selector, "orch");
    }
}

#[test]
fn master_guard_worker_to_developer_is_also_refused() {
    refuse_worker("master", "you");
}

#[test]
fn master_guard_bound_orchestrator_and_developer_can_send_in_master() {
    let (mut worker, home, recipient, dir) = fixture();
    let master = worker.state.master_room().unwrap().id;
    let orch = add(&mut worker, master, &dir, "orch");
    worker.state.bind_orchestrator(orch, home).unwrap();
    for (id, author) in [("orch", Some(orch)), ("developer", None)] {
        let mut params = json!({"room":"master","to":[recipient.0.to_string()],"text":"question"});
        if let Some(author) = author {
            params["as"] = json!(author.0.to_string());
        }
        let sent = call(&mut worker, id, "message.send", params);
        assert!(sent.ok, "{sent:?}");
        let request = worker.state.requests().last().unwrap();
        assert_eq!(request.room_id, master);
        assert_eq!(
            request.prompt.author,
            author.map_or(Author::Developer, Author::Agent)
        );
    }
    let sent = call(
        &mut worker,
        "orch-to-developer",
        "message.send",
        json!({"room":"master","as":orch.0.to_string(),"to":["you"],"text":"release decision"}),
    );
    assert!(sent.ok, "{sent:?}");
    assert_eq!(sent.result["stage"], "posted");
    worker
        .state
        .post_bus_notice(master, None, "Bus notice".into(), 1)
        .unwrap();
    assert_eq!(
        worker.state.notices(master).last().unwrap().author,
        Author::Bus
    );
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn master_guard_legacy_unbound_orchestrator_can_send_in_master() {
    let (mut worker, _, recipient, dir) = fixture();
    let master = worker.state.master_room().unwrap().id;
    let legacy = add(&mut worker, master, &dir, "legacy-orchestrator");
    worker.save(worker.state.clone()).unwrap();
    worker.state = worker.store.load().unwrap().unwrap();
    let sent = call(
        &mut worker,
        "legacy-orchestrator",
        "message.send",
        json!({"room":"master","as":legacy.0.to_string(),"to":[recipient.0.to_string()],"text":"new message"}),
    );
    assert!(sent.ok, "{sent:?}");
    let request = worker.state.requests().last().unwrap();
    assert_eq!(request.room_id, master);
    assert_eq!(request.prompt.author, Author::Agent(legacy));
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn master_guard_worker_can_send_in_own_and_other_work_rooms() {
    let (mut worker, home, sender, dir) = fixture();
    let other = worker.state.create_room("other").unwrap();
    let peer = add(&mut worker, other, &dir, "peer");
    for room in [home, other] {
        let sent = call(
            &mut worker,
            &format!("work-{}", room.0),
            "message.send",
            json!({"room":room.0.to_string(),"as":sender.0.to_string(),"to":[peer.0.to_string()],"text":"peer question"}),
        );
        assert!(sent.ok, "{sent:?}");
        let request = worker.state.requests().last().unwrap();
        assert_eq!(request.room_id, room);
        assert_eq!(request.agent_id, peer);
    }
    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn master_guard_allows_agy_orchestrator_in_master_and_enforces_room_rules() {
    use crate::messaging::coordinator::{AddAgent, BusCommand};
    use crate::messaging::orchestration::OrchestratorSpec;
    let _providers = provider_binaries();
    let (mut worker, home, _, dir) = fixture();
    worker.transport = Box::new(NoTabs);
    let master = worker.state.master_room().unwrap().id;
    let second = worker.state.create_room("second").unwrap();
    let adopted_uuid = "160d1f8b-9023-44b8-9bc7-24333effb185";

    let via_control = call(
        &mut worker,
        "agy-orch-control",
        "agent.add",
        json!({
            "room": master.0.to_string(),
            "name": "agy-lead",
            "provider": "agy",
            "cwd": dir.to_string_lossy(),
            "orchestrates": home.0.to_string(),
            "consent_project_hooks": true,
        }),
    );
    assert!(
        error_message(&via_control).contains("no tabs in tests"),
        "{via_control:?}"
    );
    let lead = worker
        .state
        .agents()
        .find(|agent| agent.name == "agy-lead")
        .expect("AGY orchestrator persisted before tab creation");
    assert_eq!(lead.provider, Provider::Agy);
    assert_eq!(lead.room_id, master);
    assert_eq!(lead.orchestrates, Some(home));
    assert!(
        messages_to(&worker, lead.id).is_empty(),
        "AGY orchestrator prompt delivers via out-of-history launch prompt, not room history"
    );
    let spool = launch_spool(&worker, lead.id);
    let saved_prompt =
        std::fs::read_to_string(spool.join(crate::messaging::orchestration::PROMPT_FILE)).unwrap();
    assert!(
        saved_prompt.contains(&format!(
            "Your room: test (id {}). Your agent name: agy-lead.",
            home.0
        )),
        "{saved_prompt}"
    );
    assert!(
        saved_prompt.contains(&format!(
            "you are agy-lead (agent {}, room {})",
            lead.id.0, master.0
        )),
        "{saved_prompt}"
    );
    assert!(!saved_prompt.contains("{{ROOM_NAME}}"));
    assert!(!saved_prompt.contains("{{ROOM_ID}}"));
    assert!(!saved_prompt.contains("{{AGENT_NAME}}"));
    assert!(!saved_prompt.contains("{{DOCS}}"));
    assert!(!saved_prompt.contains("{{WORKFLOWS_DIR}}"));

    let adopted = call(
        &mut worker,
        "agy-orch-adopted",
        "agent.add",
        json!({
            "room": master.0.to_string(),
            "name": "agy-adopted",
            "provider": "agy",
            "cwd": dir.to_string_lossy(),
            "orchestrates": second.0.to_string(),
            "extra_args": format!("--conversation {adopted_uuid}"),
            "consent_project_hooks": true,
        }),
    );
    assert!(
        error_message(&adopted).contains("no tabs in tests"),
        "{adopted:?}"
    );
    let adopted_agent = worker
        .state
        .agents()
        .find(|agent| agent.name == "agy-adopted")
        .expect("adopted AGY orchestrator persisted");
    assert_eq!(adopted_agent.provider, Provider::Agy);
    assert_eq!(adopted_agent.room_id, master);
    assert_eq!(adopted_agent.orchestrates, Some(second));
    assert_eq!(
        adopted_agent.runtime_identity.session_id.as_deref(),
        Some(adopted_uuid)
    );
    let adopted_spool = launch_spool(&worker, adopted_agent.id);
    assert_eq!(
        crate::agents::providers::launch::reserved_session(&adopted_spool).as_deref(),
        Some(adopted_uuid)
    );
    let adopted_prompt =
        std::fs::read_to_string(adopted_spool.join(crate::messaging::orchestration::PROMPT_FILE))
            .unwrap();
    assert!(
        adopted_prompt.contains(&format!(
            "Your room: second (id {}). Your agent name: agy-adopted.",
            second.0
        )),
        "{adopted_prompt}"
    );

    // Standard MASTER and orchestrator room guards still apply to AGY.
    let via_master_command = worker.control_command(BusCommand::AddAgent(AddAgent {
        room: master,
        name: "agy-master".into(),
        provider: Provider::Agy,
        cwd: dir.to_string_lossy().into_owned(),
        extra_args: String::new(),
        consent_project_hooks: true,
    }));
    assert!(via_master_command
        .unwrap_err()
        .contains("orchestrates exactly one work room"));

    let via_orch_command = worker.control_command(BusCommand::AddOrchestrator(
        AddAgent {
            room: home,
            name: "agy-orch".into(),
            provider: Provider::Agy,
            cwd: dir.to_string_lossy().into_owned(),
            extra_args: String::new(),
            consent_project_hooks: true,
        },
        OrchestratorSpec {
            room: home,
            system_prompt: None,
        },
    ));
    assert!(via_orch_command.unwrap_err().contains("MASTER"));

    drop(worker);
    std::fs::remove_dir_all(dir).unwrap();
}
