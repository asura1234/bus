use super::{BusUi, Pending};
use crate::messaging::{
    coordinator::BusCommand,
    model::{
        AgentId, BusState, Request, RequestId, RequestPhase, RoomId, AWAITING_TURN_OWNERSHIP_PROOF,
    },
};
use std::collections::BTreeMap;

pub(super) struct AgentNotices {
    error: Option<String>,
    directory_error: Option<String>,
    orchestration_unavailable: bool,
    orchestration_target: Option<RoomId>,
    exit_error: Option<String>,
}

#[derive(Eq, PartialEq)]
pub(super) struct RequestNotices {
    reason: Option<String>,
    detail: Option<String>,
}

impl RequestNotices {
    fn from_request(request: &Request) -> Option<Self> {
        if request.phase == RequestPhase::Submitting
            && request.failure_reason.is_none()
            && request.submission_error.as_deref() == Some(AWAITING_TURN_OWNERSHIP_PROOF)
        {
            return None;
        }
        (request.failure_reason.is_some() || request.submission_error.is_some()).then(|| Self {
            reason: request.failure_reason.clone(),
            detail: request.submission_error.clone(),
        })
    }

    pub(super) fn seed(state: &BusState) -> BTreeMap<RequestId, Self> {
        state
            .live_requests()
            .filter_map(|request| Self::from_request(request).map(|notice| (request.id, notice)))
            .collect()
    }

    fn deliberate(&self) -> bool {
        crate::messaging::model::classify_request_failure(self.reason.as_deref().unwrap_or(""))
            .is_deliberate()
    }
}

impl BusUi {
    /// Durable request diagnostics must not borrow the agent's latest error:
    /// an intervening failure or an archived request still owns its cause.
    /// Archived requests are immutable and were already observed while live or at
    /// seed time; only requests that moved into the archive since `previous`
    /// need a delta check when `history` changed.
    pub(super) fn sync_request_notices(&mut self, previous: &BusState) {
        let mut live_ids = std::collections::BTreeSet::new();
        for request in self.snapshot.state.live_requests() {
            let Some(current) = RequestNotices::from_request(request) else {
                self.observed_request_notices.remove(&request.id);
                continue;
            };
            live_ids.insert(request.id);
            record_request_notice(&mut self.observed_request_notices, request, current);
        }
        if !std::sync::Arc::ptr_eq(previous.history(), self.snapshot.state.history()) {
            for request in self
                .snapshot
                .state
                .history()
                .newly_archived_requests_since(previous.history())
            {
                if let Some(current) = RequestNotices::from_request(request) {
                    record_request_notice(&mut self.observed_request_notices, request, current);
                }
            }
        }
        self.observed_request_notices
            .retain(|id, _| live_ids.contains(id));
    }

    pub(super) fn record_command_failure(
        &mut self,
        pending: &Pending,
        error: &str,
        recovered: bool,
        keep: bool,
    ) {
        let (agent, field, path) = match &pending.command {
            BusCommand::AddAgent(input) | BusCommand::AddOrchestrator(input, _) => (
                Some(input.name.as_str()),
                error.contains("PWD").then_some("pwd"),
                Some(input.cwd.clone()),
            ),
            BusCommand::AttachFile(_, path) => (None, Some("file"), Some(path.clone())),
            BusCommand::RemoveFile(_, path) => {
                (None, Some("file"), Some(path.display().to_string()))
            }
            BusCommand::Suggestions { input, .. } => (None, Some("path"), Some(input.clone())),
            _ => (None, None, None),
        };
        tracing::warn!(
            event = "bus.command.failed",
            command_id = pending.id,
            command = crate::messaging::perf::command_name(&pending.command),
            room_id = ?command_room(&pending.command).map(|room| room.0),
            agent_id = ?command_agent(&pending.command).map(|agent| agent.0),
            agent = agent.unwrap_or(""),
            field = field.unwrap_or(""),
            path = path.as_deref().unwrap_or(""),
            recovered,
            keep,
            %error,
        );
    }

    pub(super) fn sync_agent_notices(&mut self) {
        let mut observed = BTreeMap::new();
        for agent in self.snapshot.state.agents() {
            let current = AgentNotices {
                error: agent.actionable_error.clone(),
                directory_error: agent.working_directory_error.clone(),
                orchestration_unavailable: self.snapshot.state.orchestration_is_unavailable(agent),
                orchestration_target: agent
                    .orchestrates
                    .or(agent.unavailable_orchestration_target),
                exit_error: agent
                    .exit_snapshot
                    .as_ref()
                    .and_then(|exit| exit.error.clone()),
            };
            let previous = self.observed_agent_notices.get(&agent.id);
            if current.error != current.directory_error
                && previous.is_none_or(|previous| previous.error != current.error)
            {
                if let Some(error) = &current.error {
                    // Launch readiness is progress, not a failure: it clears
                    // once the provider terminal or hooks report in, so it
                    // stays out of the error-pipe notice. Real agent errors
                    // keep their WARN.
                    if crate::messaging::model::is_launch_wait_error(error) {
                        tracing::debug!(
                            event = "bus.agent.launch_wait",
                            agent_id = agent.id.0,
                            agent = %agent.name,
                            room_id = agent.room_id.0,
                        );
                    } else {
                        tracing::warn!(
                            event = "bus.agent.notice",
                            agent_id = agent.id.0,
                            agent = %agent.name,
                            room_id = agent.room_id.0,
                            %error,
                        );
                    }
                }
            }
            if previous.is_none_or(|previous| previous.exit_error != current.exit_error) {
                if let Some(error) = &current.exit_error {
                    let exit = agent
                        .exit_snapshot
                        .as_ref()
                        .expect("exit error has a snapshot");
                    tracing::warn!(
                        event = "bus.agent.exit_snapshot_failed",
                        agent_id = agent.id.0,
                        room_id = agent.room_id.0,
                        launch_id = exit.launch_id.as_deref().unwrap_or(""),
                        terminal_id = %exit.terminal_id,
                        %error,
                    );
                }
            }
            if previous.is_none_or(|previous| previous.directory_error != current.directory_error) {
                if let Some(error) = &current.directory_error {
                    tracing::warn!(
                        event = "bus.agent.working_directory_failed",
                        agent_id = agent.id.0,
                        agent = %agent.name,
                        room_id = agent.room_id.0,
                        path = %agent.cwd.display(),
                        %error,
                    );
                }
            }
            if current.orchestration_unavailable
                && previous.is_none_or(|previous| {
                    !previous.orchestration_unavailable
                        || previous.orchestration_target != current.orchestration_target
                })
            {
                let target = current
                    .orchestration_target
                    .map_or_else(|| "unassigned".into(), |room| room.0.to_string());
                tracing::warn!(
                    event = "bus.agent.orchestration_room_unavailable",
                    agent_id = agent.id.0,
                    agent = %agent.name,
                    room_id = agent.room_id.0,
                    target_room_id = %target,
                    error = "Orchestrated room is unavailable",
                );
            }
            observed.insert(agent.id, current);
        }
        self.observed_agent_notices = observed;
    }

    pub(super) fn sync_snapshot_error(&mut self) {
        let error = self.snapshot.error.as_deref();
        if error == self.observed_snapshot_error.as_deref() {
            return;
        }
        if let Some(error) = error {
            let mut awaiting_acknowledgement = false;
            for pending in self
                .pending
                .iter()
                .filter(|pending| pending.id <= self.snapshot.last_command_id)
            {
                match &pending.result {
                    Some(Err(cause)) if cause == error => {
                        // The contextual command record owns this projection,
                        // including coalesced snapshots of later commands.
                        self.observed_snapshot_error = Some(error.into());
                        return;
                    }
                    None => awaiting_acknowledgement = true,
                    _ => {}
                }
            }
            if awaiting_acknowledgement {
                return;
            }
            let event = if super::storage_paused_error(error) {
                "bus.storage.paused"
            } else {
                "bus.coordinator.error"
            };
            tracing::warn!(
                event,
                last_command_id = self.snapshot.last_command_id,
                %error,
            );
        }
        self.observed_snapshot_error = error.map(str::to_owned);
    }
}

fn record_request_notice(
    observed: &mut BTreeMap<RequestId, RequestNotices>,
    request: &Request,
    current: RequestNotices,
) {
    if observed.get(&request.id) != Some(&current) {
        let _report = crate::utils::error_pipe::suppress(request.is_error_report());
        if current.deliberate() {
            tracing::info!(
                event = "bus.request.closed",
                request_id = request.id.0,
                message_id = request.prompt.id.0,
                agent_id = request.agent_id.0,
                room_id = request.room_id.0,
                reason = current.reason.as_deref().unwrap_or(""),
                detail = current.detail.as_deref().unwrap_or(""),
            );
        } else {
            tracing::warn!(
                event = "bus.request.failed",
                request_id = request.id.0,
                message_id = request.prompt.id.0,
                agent_id = request.agent_id.0,
                room_id = request.room_id.0,
                reason = current.reason.as_deref().unwrap_or(""),
                detail = current.detail.as_deref().unwrap_or(""),
            );
        }
        observed.insert(request.id, current);
    }
}

pub(super) fn command_room(command: &BusCommand) -> Option<RoomId> {
    match command {
        BusCommand::RenameRoom(room, _)
        | BusCommand::SetRoomSound(room, _)
        | BusCommand::SetRoomSoundName(room, _)
        | BusCommand::SetRoomHistoryFilters(room, _)
        | BusCommand::DeleteRoom(room)
        | BusCommand::SelectRoom(room)
        | BusCommand::MarkRoomSeen(room)
        | BusCommand::SetDraftText(room, _)
        | BusCommand::SetRecipients(room, _)
        | BusCommand::AttachFile(room, _)
        | BusCommand::RemoveFile(room, _)
        | BusCommand::Submit(room, _)
        | BusCommand::SubmitQueued(room, _)
        | BusCommand::SubmitWithMode(room, _, _, _) => Some(*room),
        BusCommand::AddAgent(input) | BusCommand::AddOrchestrator(input, _) => Some(input.room),
        _ => None,
    }
}

pub(super) fn command_agent(command: &BusCommand) -> Option<AgentId> {
    match command {
        BusCommand::RenameAgent(agent, _)
        | BusCommand::DeleteAgent(agent)
        | BusCommand::SetDetails(agent, _)
        | BusCommand::FocusTerminal(agent)
        | BusCommand::CompleteHookSetup(agent) => Some(*agent),
        _ => None,
    }
}
