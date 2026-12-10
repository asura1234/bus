//! Dev variant only: names every clickable region of the frame just laid out
//! and hands them to the coordinator's `ui hits`, so the TUI driver can click
//! `room:review` or `new-agent` instead of guessing cells.
use super::super::deletion::DeleteTarget;
use super::super::BusUi;
use super::{Action, SoundTarget};
use crate::messaging::coordinator::ui_hits::{publish, UiHit};
use crate::messaging::model::{AgentId, Provider, RoomId};

impl BusUi {
    pub(super) fn publish_hits(&self, cols: u16, rows: u16) {
        let hits = self
            .view
            .hits
            .iter()
            .map(|hit| UiHit {
                name: self.hit_name(&hit.action),
                row: hit.rect.y,
                col: hit.rect.x,
                width: hit.rect.width,
                height: hit.rect.height,
            })
            .collect();
        publish(cols, rows, hits);
    }

    fn room_name(&self, id: RoomId) -> String {
        self.snapshot
            .state
            .room(id)
            .map_or_else(|| id.0.to_string(), |room| room.name.clone())
    }

    fn agent_name(&self, id: AgentId) -> String {
        self.snapshot
            .state
            .agent(id)
            .map_or_else(|| id.0.to_string(), |agent| agent.name.clone())
    }

    fn sound_target(&self, target: &SoundTarget) -> String {
        match target {
            SoundTarget::Developer => "you".into(),
            SoundTarget::Room(id) => self.room_name(*id),
            SoundTarget::AllRooms => "all-rooms".into(),
        }
    }

    pub(in crate::client::rooms) fn hit_name(&self, action: &Action) -> String {
        let file = |path: &std::path::Path| {
            path.file_name().map_or_else(
                || path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            )
        };
        let way = |up: bool| if up { "up" } else { "down" };
        match action {
            Action::Delete(DeleteTarget::Room(id)) => {
                format!("delete-room:{}", self.room_name(*id))
            }
            Action::Delete(DeleteTarget::Agent(id)) => {
                format!("delete-agent:{}", self.agent_name(*id))
            }
            Action::CancelDelete => "cancel-delete".into(),
            Action::ConfirmDelete => "confirm-delete".into(),
            Action::Room(id) => format!("room:{}", self.room_name(*id)),
            Action::Agent(id) => format!("agent:{}", self.agent_name(*id)),
            Action::NewRoom => "new-room".into(),
            Action::ReviewAgentSetup(id) => format!("review-agent-setup:{id}"),
            Action::DismissProvisionalAgent(id) => format!(
                "delete-agent:{}",
                self.agent_creations
                    .get(id)
                    .map_or_else(|| id.to_string(), |creation| creation.name.clone())
            ),
            Action::NewAgent => "new-agent".into(),
            Action::ScrollFiles(up) => format!("scroll-files:{}", way(*up)),
            Action::Composer => "composer".into(),
            Action::Search => "find-query".into(),
            Action::Reply(source, _) => format!("reply:{}", source.0),
            Action::ToggleToYou => "filter-to-you".into(),
            Action::ToggleFromYou => "filter-from-you".into(),
            Action::DeliveryMode => "delivery-mode".into(),
            Action::ChooseDelivery(mode) => format!(
                "delivery-mode:{}",
                match mode {
                    crate::messaging::model::SendMode::Interrupt => "interrupt",
                    crate::messaging::model::SendMode::Steer => "steer",
                    crate::messaging::model::SendMode::Queue => "queue",
                }
            ),
            Action::Recipients => "recipients".into(),
            Action::Recipient(Some(id)) => format!("recipient:{}", self.agent_name(*id)),
            Action::Recipient(None) => "recipient:none".into(),
            Action::Files => "files".into(),
            Action::RemoveFile(path) => format!("remove-file:{}", file(path)),
            Action::OpenFile(path) => format!("file:{}", file(path)),
            Action::Details(id) => format!("details:{}", self.agent_name(*id)),
            Action::Field(index) => format!("field:{index}"),
            // The names `agent add --provider` takes.
            Action::Provider(Provider::ClaudeCode) => "provider:claude".into(),
            Action::Provider(Provider::ClaudeDs) => "provider:claude-ds".into(),
            Action::Provider(Provider::ClaudeArgon) => "provider:claude-argon".into(),
            Action::Provider(Provider::ClaudeGpt) => "provider:claude-gpt".into(),
            Action::Provider(Provider::Codex) => "provider:codex".into(),
            Action::Provider(Provider::Cursor) => "provider:cursor".into(),
            Action::Provider(Provider::Grok) => "provider:grok".into(),
            Action::Provider(Provider::Kimi) => "provider:kimi".into(),
            Action::Provider(Provider::Agy) => "provider:agy".into(),
            #[cfg(feature = "dev-tools")]
            Action::Provider(Provider::Fake) => "provider:fake".into(),
            Action::Orchestrates => "orchestrates".into(),
            Action::Suggestion(index) => format!("suggestion:{index}"),
            Action::Settings => "settings".into(),
            Action::ToggleColorBlindMode => "color-blind".into(),
            Action::TogglePerfOverlay => "perf-overlay".into(),
            Action::OpenErrorOrchestrator => "error-orchestrator".into(),
            Action::OpenDeliveryDashboard => "delivery-dashboard".into(),
            Action::ChooseErrorOrchestrator(id) => format!(
                "error-orchestrator-choice:{}",
                id.map_or_else(|| "Off".into(), |id| self.agent_name(id))
            ),
            Action::EditFeishuRecipient => "feishu-recipient".into(),
            Action::EditFeishuCli => "feishu-cli-path".into(),
            Action::ToggleFeishuNotifications => "feishu-notifications".into(),
            Action::CycleSound(SoundTarget::Developer, next) => format!(
                "developer-sound:{}",
                if *next { "next" } else { "previous" }
            ),
            Action::ToggleSound(target) => format!("sound:{}", self.sound_target(target)),
            Action::CycleSound(target, next) => format!(
                "sound-{}:{}",
                if *next { "next" } else { "previous" },
                self.sound_target(target)
            ),
            Action::ToggleMaxCompactionsPerAgent => "compaction-limit:toggle".into(),
            Action::AdjustCompactionLimit(up) => format!("compaction-limit:{}", way(*up)),
            Action::ToggleIdleAgentsAlert => "idle-agents-alert:toggle".into(),
            Action::AdjustIdleAgentsAlert(up) => format!("idle-agents-alert:{}", way(*up)),
            Action::ToggleIdleAlertMinutes => "idle-alert-minutes:toggle".into(),
            Action::AdjustIdleAlertMinutes(up) => format!("idle-alert-minutes:{}", way(*up)),
            Action::ToggleDiskWarningGb => "disk-warning:toggle".into(),
            Action::AdjustDiskWarningGb(up) => format!("disk-warning:{}", way(*up)),
            Action::ToggleDiskCriticalGb => "disk-critical:toggle".into(),
            Action::AdjustDiskCriticalGb(up) => format!("disk-critical:{}", way(*up)),
            Action::AdjustSidebarWidth(up) => format!("sidebar-width:{}", way(*up)),
            Action::Cancel => "cancel".into(),
            Action::Add => "add".into(),
        }
    }
}
