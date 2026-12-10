//! The single Bus coordinator. UI commands/snapshots contain data only.
mod agent_creation;
pub(crate) mod agents;
pub(crate) mod attention;
mod automatic_input;
mod callback_gc;
mod deletion_identity;
mod delivery;
mod disk_space;
mod error_pipe;
#[cfg(test)]
#[path = "tests/error_pipe_test.rs"]
pub(crate) mod error_pipe_tests;
mod exit_snapshot;
mod expiry;
mod first_message;
mod follower_status;
pub(crate) use follower_status::FollowerStatus;
mod launch_metrics;
mod native_delivery;
#[cfg(test)]
#[path = "tests/operational_notice_retirement_test.rs"]
mod operational_notice_retirement_tests;
mod poll;
mod presentation;
mod provider_failure;
mod recovery;
#[cfg(test)]
#[path = "tests/reply_delivery_support_test.rs"]
pub(crate) mod reply_delivery_support;
#[cfg(test)]
#[path = "tests/reply_routing_test.rs"]
mod reply_routing_tests;
mod restart_handoff;
#[cfg(test)]
#[path = "tests/retired_github_watch_test.rs"]
mod retired_github_watch_tests;
#[cfg(test)]
#[path = "tests/retired_room_digest_test.rs"]
mod retired_room_digest_tests;
mod startup;
mod startup_diagnostics;
#[cfg(test)]
pub(crate) use restart_handoff::test_restart_plan;
pub(crate) use restart_handoff::{restart_plan_pending, take_restart_plan};
mod startup_recovery;
mod startup_retry;
mod storage;
mod worker;
mod working_directory;
use storage::{CoordinatorLease, StoragePause};
use worker::Worker;

#[path = "callbacks.rs"]
mod callback_runtime;
#[path = "commands.rs"]
mod commands;
#[path = "control/mod.rs"]
mod control_dispatch;
#[path = "dialogs.rs"]
mod dialogs;
pub(crate) mod resume;
#[path = "settings.rs"]
mod settings_runtime;
#[cfg(test)]
use crate::messaging::model::UNBOUND_SETTLE_MS;
use crate::messaging::{
    control::server as control,
    diagnostics,
    model::{
        AgentId, AgentRecipients, AgentRuntimeIdentity, Author, BusState, CallbackDisposition,
        CallbackEventKind, CallbackRejection, Draft, ModelError, PromptId, Provider,
        ProviderCallback, Request, RequestId, RequestPhase, Room, RoomAgent, RoomHistoryFilters,
        RoomId, RoomKind, RuntimeStatus, SubmissionOutcome,
    },
    native::{BusTransport, Transport},
    orchestration as orchestrator,
    prefs::settings,
    storage::{io, state_store::JsonStore},
};
use crate::protocol::api::{
    client::ConnectionTarget,
    schema::{self, Method, ResponseResult},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Debug)]
pub(crate) enum BusCommand {
    CreateRoom(String),
    RenameRoom(RoomId, String),
    SetRoomSound(RoomId, bool),
    /// A system sound name, or None for Bus's own ding.
    SetRoomSoundName(RoomId, Option<String>),
    SetRoomHistoryFilters(RoomId, RoomHistoryFilters),
    /// Every work room's sound on or off, also what new work rooms start with.
    SetAllRoomsSound(bool),
    /// Every work room's sound name (None is Bus's own ding), also saved for new rooms.
    SetAllRoomsSoundName(Option<String>),
    SetMaxCompactionsPerAgent(u32),
    SetMaxCompactionsPerAgentEnabled(bool),
    SetIdleAgentsAlert(u32),
    SetIdleAgentsAlertEnabled(bool),
    SetIdleAlertMinutes(u32),
    SetIdleAlertMinutesEnabled(bool),
    SetDiskWarningGb(u32),
    SetDiskWarningGbEnabled(bool),
    SetDiskCriticalGb(u32),
    SetDiskCriticalGbEnabled(bool),
    /// The room sidebar's width in cells, clamped to the settings range.
    SetSidebarWidth(u16),
    SetErrorOrchestrator(Option<String>),
    SetFeishuRecipient(String),
    SetFeishuCliPath(Option<String>),
    SetFeishuNotifications(bool),
    /// Installed system sound for developer alerts; None selects the system default.
    SetDeveloperSoundName(Option<String>),
    SetDeveloperSoundEnabled(bool),
    RenameAgent(AgentId, String),
    DeleteRoom(RoomId),
    DeleteAgent(AgentId),
    SelectRoom(RoomId),
    LeaveRoom,
    /// Dev `room seen`; the shell marks rooms seen with SelectRoom.
    MarkRoomSeen(RoomId),
    SetDraftText(RoomId, String),
    SetRecipients(RoomId, AgentRecipients),
    AttachFile(RoomId, String),
    RemoveFile(RoomId, PathBuf),
    Submit(RoomId, crate::messaging::model::Draft),
    /// Legacy Alt+Enter submission, with the same default interrupt delivery.
    SubmitQueued(RoomId, crate::messaging::model::Draft),
    SubmitWithMode(
        RoomId,
        crate::messaging::model::Draft,
        crate::messaging::model::SendMode,
        Option<crate::messaging::model::PromptId>,
    ),
    SetDetails(AgentId, bool),
    AddAgent(AddAgent),
    /// Adds a MASTER agent, launched with its orchestrator system prompt.
    AddOrchestrator(AddAgent, orchestrator::OrchestratorSpec),
    FocusTerminal(AgentId),
    CompleteHookSetup(AgentId),
    Suggestions {
        query_id: u64,
        input: String,
        directories_only: bool,
    },
    Control(control::ControlCall),
    /// A durable spool hint, never provider event data or ownership proof.
    CallbackReady(String),
    Shutdown,
}

impl BusCommand {
    pub(crate) fn submission_room(&self) -> Option<RoomId> {
        match self {
            Self::Submit(room, _)
            | Self::SubmitQueued(room, _)
            | Self::SubmitWithMode(room, _, _, _) => Some(*room),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum BusEvent {
    /// Explicit dev navigation request; enqueueing does not prove it is visible yet.
    DevFocusRequested {
        room: RoomId,
        agent: Option<AgentId>,
        form_generation: Option<u64>,
    },
    /// Dev `quit`: run the UI's own save-and-quit, as Ctrl+Q does.
    DevQuitRequested,
    /// The coordinator saved these global settings; the UI applies them.
    SettingsChanged(settings::BusSettings),
    FeishuStatusChanged(attention::Status),
    /// Outcome of this exact command, independent of later snapshot acknowledgements.
    CommandFinished {
        command_id: u64,
        result: Result<(), String>,
    },
    Suggestions {
        query_id: u64,
        result: Result<Vec<crate::agents::providers::suggest::PathSuggestion>, String>,
    },
    AgentAdded {
        agent: AgentId,
        command_id: u64,
    },
    /// Emitted when an add command failed after saving its roster entry, so the
    /// client can bind or clean up that exact agent by command ID.
    AgentLaunchFailed {
        agent: AgentId,
        command_id: u64,
    },
    RoomCreated {
        room: RoomId,
        command_id: u64,
    },
    TerminalFocused {
        agent: AgentId,
        pane_id: String,
    },
    StorageRecovered,
    SetupRequired {
        command_id: u64,
        input: AddAgent,
        orchestrator: Option<orchestrator::OrchestratorSpec>,
        notice: crate::agents::providers::launch::SetupNotice,
    },
    /// A deletion finished, but these terminals were no longer Bus-owned and were left open.
    TerminalsLeftOpen(Vec<LeftOpenTerminal>),
}

/// The native terminal a deleted agent was last bound to, left untouched.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct LeftOpenTerminal {
    pub(crate) agent_id: AgentId,
    pub(crate) agent_name: String,
    pub(crate) pane_id: String,
    pub(crate) terminal_id: String,
    pub(crate) reason: LeftOpenReason,
    /// Why Bus did not close it and what the caller may do, shared by the
    /// CLI result and diagnostic log.
    pub(crate) message: String,
}

/// Why a deletion left an agent's terminal open.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LeftOpenReason {
    /// The provider exited and the server refused to close its terminal.
    ProviderExited,
    /// The terminal runs a provider session that may not be Bus's to end.
    SessionMoved,
}

impl LeftOpenTerminal {
    pub(crate) fn new(
        agent_id: AgentId,
        agent_name: String,
        pane_id: String,
        terminal_id: String,
        reason: LeftOpenReason,
    ) -> Self {
        let message = match reason {
            LeftOpenReason::ProviderExited => format!(
                "The agent's provider exited and Bus could not close its terminal, for example because another agent or session now runs there, so Bus left the terminal open; close pane {pane_id} yourself if it is no longer needed."
            ),
            LeftOpenReason::SessionMoved => format!(
                "The agent's terminal now runs another provider session that may not be Bus's to end, so Bus left it open; close pane {pane_id} yourself if it is no longer needed."
            ),
        };
        Self {
            agent_id,
            agent_name,
            pane_id,
            terminal_id,
            reason,
            message,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct BusSnapshot {
    pub(crate) state: BusState,
    pub(crate) revision: u64,
    pub(crate) last_command_id: u64,
    pub(crate) error: Option<String>,
}

/// Full saves performed inside one serialized coordinator operation.
#[cfg(test)]
#[derive(Debug)]
pub(crate) struct TestSaveObservation {
    pub(crate) command_id: Option<u64>,
    pub(crate) operation: &'static str,
    pub(crate) full_saves: u64,
}

pub(crate) struct BusHandle {
    _control: Option<control::Server>,
    commands: mpsc::SyncSender<(u64, BusCommand)>,
    snapshots: Arc<Mutex<Arc<BusSnapshot>>>,
    events: mpsc::Receiver<BusEvent>,
}

pub(crate) const DEFAULT_SESSION: &str = "bus";
/// Why a MASTER agent needs a room: its system prompt names that room at launch.
pub(crate) const MASTER_AGENT_NEEDS_ROOM: &str = "A MASTER agent orchestrates exactly one work room for its whole life: add it with --orchestrates ROOM (create the work room first)";

/// How long Bus holds delivery after an agent begins a turn of its own,
/// unless that turn's Stop arrives first.
const OWN_TURN_GRACE: Duration = Duration::from_secs(10);
const COMMAND_QUEUE_CAPACITY: usize = 256;

impl BusHandle {
    #[cfg(test)]
    pub(crate) fn test_channel(
        snapshot: Arc<BusSnapshot>,
    ) -> (Self, mpsc::Receiver<(u64, BusCommand)>) {
        let (commands, receiver) = mpsc::sync_channel(COMMAND_QUEUE_CAPACITY);
        let (_, events) = mpsc::channel();
        (
            Self {
                _control: None,
                commands,
                snapshots: Arc::new(Mutex::new(snapshot)),
                events,
            },
            receiver,
        )
    }

    /// A real coordinator thread over `seed`, saved to `data_dir`, whose
    /// terminal server lists no agents. The extra sender injects dev calls the
    /// way the dev control socket does.
    #[cfg(test)]
    pub(crate) fn start_for_test(
        data_dir: PathBuf,
        seed: &BusState,
    ) -> (Self, mpsc::SyncSender<(u64, BusCommand)>) {
        let (handle, commands, _) = Self::start_for_test_observing_saves(data_dir, seed);
        (handle, commands)
    }

    /// The same fixture with full-save counts for UI handlers and periodic ticks.
    #[cfg(test)]
    pub(crate) fn start_for_test_observing_saves(
        data_dir: PathBuf,
        seed: &BusState,
    ) -> (
        Self,
        mpsc::SyncSender<(u64, BusCommand)>,
        mpsc::Receiver<TestSaveObservation>,
    ) {
        struct NoAgents;
        impl Transport for NoAgents {
            fn request(
                &mut self,
                _: Method,
            ) -> Result<ResponseResult, crate::messaging::native::TransportError> {
                Ok(ResponseResult::AgentList { agents: vec![] })
            }
        }
        io::private_dir(&data_dir).unwrap();
        JsonStore::new(data_dir.join("state.json"))
            .save(seed)
            .unwrap();
        let mut worker = Worker::open(data_dir, Box::new(NoAgents)).unwrap();
        worker.dev_enabled = true;
        let (save_tx, save_rx) = mpsc::channel();
        worker.test_save_observations = Some(save_tx);
        let snapshots = Arc::new(Mutex::new(Arc::new(worker.snapshot())));
        let (commands, receiver) = mpsc::sync_channel(COMMAND_QUEUE_CAPACITY);
        let (event_tx, events) = mpsc::channel();
        let shared = Arc::clone(&snapshots);
        std::thread::spawn(move || worker.run(receiver, event_tx, shared));
        (
            Self {
                _control: None,
                commands: commands.clone(),
                snapshots,
                events,
            },
            commands,
            save_rx,
        )
    }

    pub(crate) fn start(data_dir: PathBuf, target: ConnectionTarget) -> Result<Self, String> {
        let mut worker = Worker::open(data_dir.clone(), Box::new(BusTransport::new(target)))?;
        worker.dev_enabled = diagnostics::dev_enabled();
        worker.settings_path = settings::path();
        worker.refresh_error_pipe_at(io::now_ms());
        if let Err(error) = worker.apply_global_settings() {
            tracing::warn!(%error, "global Bus settings not applied");
            worker.error = Some(error);
        }
        let snapshots = Arc::new(Mutex::new(Arc::new(worker.snapshot())));
        let (commands, receiver) = mpsc::sync_channel(COMMAND_QUEUE_CAPACITY);
        // Every session runs the control socket; `dev_enabled` only gates
        // the dev-tier methods.
        let follower_status = FollowerStatus::new(Arc::clone(&snapshots), &worker);
        let control = crate::messaging::control::server::start_with_follower_status(
            &data_dir,
            commands.clone(),
            follower_status,
        )?;
        let (event_tx, events) = mpsc::channel();
        let shared = Arc::clone(&snapshots);
        std::thread::Builder::new()
            .name("bus-coordinator".into())
            .spawn(move || worker.run(receiver, event_tx, shared))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            _control: Some(control),
            commands,
            snapshots,
            events,
        })
    }

    pub(crate) fn try_send(&self, command_id: u64, command: BusCommand) -> Result<(), String> {
        self.commands
            .try_send((command_id, command))
            .map_err(|e| e.to_string())
    }

    /// Read once in event/update handling; never block compose/render.
    pub(crate) fn snapshot(&self) -> Option<Arc<BusSnapshot>> {
        self.snapshots
            .try_lock()
            .ok()
            .map(|value| Arc::clone(&value))
    }
    pub(crate) fn try_event(&self) -> Option<BusEvent> {
        self.events.try_recv().ok()
    }
}

#[cfg(test)]
#[path = "tests/perf_test.rs"]
mod perf_tests;
#[cfg(test)]
#[path = "tests/steering_test.rs"]
mod steering_tests;
#[cfg(test)]
#[path = "tests/poll_test.rs"]
mod tests;
#[cfg(all(test, feature = "dev-tools"))]
pub(crate) use tests::compaction_tests::poll_observed_grok_banner;

use crate::agents::providers::launch;
use crate::agents::providers::spool as callbacks;
pub(crate) use agents::AddAgent;
#[cfg(test)]
pub(crate) use control_dispatch::dev_tier_mentions;
pub(crate) use control_dispatch::method_spec;
#[cfg(feature = "dev-tools")]
pub(crate) use control_dispatch::ui_hits;
pub(crate) use control_dispatch::{Tier, METHODS};
pub(crate) use presentation::{current_form_generation, publish_form_generation};
pub(crate) mod usage;
