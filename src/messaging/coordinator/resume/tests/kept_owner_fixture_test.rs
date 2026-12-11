use std::path::Path;

use super::NativeResumeContext;
use crate::messaging::{
    identity,
    model::{BusState, Provider},
    storage::state_store::JsonStore,
};

pub(crate) fn save(root: &Path, deleted: bool) -> (String, NativeResumeContext) {
    std::fs::create_dir_all(root).unwrap();
    let mut state = BusState::new();
    let room = state.create_room("work").unwrap();
    // The server saves Claude as the harness kind, including for claude-ds.
    let provider = if deleted {
        Provider::ClaudeDs
    } else {
        Provider::Codex
    };
    let agent = state
        .create_agent(room, "saved-worker", provider, root.into(), None)
        .unwrap();
    if deleted {
        state.prepare_delete_agent(agent).unwrap();
        state.delete_agent(agent, 1).unwrap();
    }
    JsonStore::new(root.join("state.json"))
        .save(&state)
        .unwrap();
    let context = NativeResumeContext {
        root: Some(root.into()),
        session_name: Some("bus".into()),
        config_root: root.join("herdr-config"),
        project: root.into(),
        binary: std::env::current_exe().unwrap(),
    };
    (identity::managed_name(room, agent), context)
}

pub(crate) fn save_agy_unstarted_and_bind(
    root: &Path,
    launch_id: &str,
    session: Option<&str>,
) -> (String, NativeResumeContext) {
    use crate::agents::providers::{agy, spool, ProviderKind};
    use crate::messaging::model::AgentRuntimeIdentity;

    let project = root.join("project");
    std::fs::create_dir_all(&project).unwrap();
    let binary = std::env::current_exe().unwrap();
    let mut state = BusState::new();
    let work_room = state.create_room("team").unwrap();
    let master = state.ensure_master_room();
    let agent = state
        .create_agent(master, "lead", Provider::Agy, project.clone(), None)
        .unwrap();
    state.bind_orchestrator(agent, work_room).unwrap();
    state
        .set_agent_runtime_identity(
            agent,
            AgentRuntimeIdentity {
                launch_id: Some(launch_id.into()),
                terminal_id: Some("old-terminal".into()),
                pane_id: Some("w1:p1".into()),
                session_id: session.map(str::to_owned),
            },
        )
        .unwrap();
    JsonStore::new(root.join("state.json"))
        .save(&state)
        .unwrap();
    let capture = root.join("callbacks").join(launch_id);
    if !capture.join("manifest.json").is_file() {
        spool::initialize(
            &capture,
            &spool::Manifest {
                routing_key: spool::RoutingKey(agent.0),
                provider: ProviderKind::Agy,
                launch_id: launch_id.into(),
            },
        )
        .unwrap();
        agy::project_hooks::install(&project, &binary).unwrap();
        agy::statusline::install(&capture, &project, &binary, &[], false).unwrap();
    }
    let context = NativeResumeContext {
        root: Some(root.into()),
        session_name: Some("bus".into()),
        config_root: root.join("herdr-config"),
        project,
        binary,
    };
    (identity::managed_name(master, agent), context)
}
