use super::BusUi;
use crate::messaging::{
    coordinator::BusCommand,
    model::{AgentId, RoomId},
};

impl BusUi {
    /// The coordinator echoes the saved settings for every stepper press
    /// before that press's command is finished, so a quick second press
    /// would be undone by the first press's echo. A stepper value whose
    /// command is still pending stays as shown; the final echo matches it.
    pub(in crate::client::rooms) fn receive_settings(
        &mut self,
        mut settings: crate::messaging::prefs::settings::BusSettings,
    ) {
        let pending = |is: fn(&BusCommand) -> bool| {
            self.pending
                .iter()
                .any(|p| p.result.is_none() && is(&p.command))
        };
        if pending(|command| matches!(command, BusCommand::SetSidebarWidth(_))) {
            settings.sidebar_width = self.settings.sidebar_width;
        }
        if pending(|command| matches!(command, BusCommand::SetFeishuNotifications(_))) {
            settings.feishu_notifications = self.settings.feishu_notifications;
        }
        if pending(|command| matches!(command, BusCommand::SetDeveloperSoundName(_))) {
            settings.developer_sound = self.settings.developer_sound.clone();
        }
        if pending(|command| matches!(command, BusCommand::SetDeveloperSoundEnabled(_))) {
            settings.developer_sound_enabled = self.settings.developer_sound_enabled;
        }
        if pending(|command| matches!(command, BusCommand::SetMaxCompactionsPerAgent(_))) {
            settings.max_compactions_per_agent = self.settings.max_compactions_per_agent;
        }
        if pending(|command| matches!(command, BusCommand::SetMaxCompactionsPerAgentEnabled(_))) {
            settings.max_compactions_per_agent_enabled =
                self.settings.max_compactions_per_agent_enabled;
        }
        if pending(|command| matches!(command, BusCommand::SetIdleAgentsAlert(_))) {
            settings.idle_agents_alert = self.settings.idle_agents_alert;
        }
        if pending(|command| matches!(command, BusCommand::SetIdleAgentsAlertEnabled(_))) {
            settings.idle_agents_alert_enabled = self.settings.idle_agents_alert_enabled;
        }
        if pending(|command| matches!(command, BusCommand::SetIdleAlertMinutes(_))) {
            settings.idle_alert_minutes = self.settings.idle_alert_minutes;
        }
        if pending(|command| matches!(command, BusCommand::SetIdleAlertMinutesEnabled(_))) {
            settings.idle_alert_minutes_enabled = self.settings.idle_alert_minutes_enabled;
        }
        if pending(|command| matches!(command, BusCommand::SetDiskWarningGb(_))) {
            settings.disk_warning_gb = self.settings.disk_warning_gb;
        }
        if pending(|command| matches!(command, BusCommand::SetDiskWarningGbEnabled(_))) {
            settings.disk_warning_gb_enabled = self.settings.disk_warning_gb_enabled;
        }
        if pending(|command| matches!(command, BusCommand::SetDiskCriticalGb(_))) {
            settings.disk_critical_gb = self.settings.disk_critical_gb;
        }
        if pending(|command| matches!(command, BusCommand::SetDiskCriticalGbEnabled(_))) {
            settings.disk_critical_gb_enabled = self.settings.disk_critical_gb_enabled;
        }
        self.settings = settings;
    }

    /// Re-reads the shared settings file and merges it through `receive_settings`,
    /// preserving any field that still has an in-flight command.
    pub(in crate::client::rooms) fn refresh_settings_from_disk(&mut self) {
        let Some(path) = self.settings_path.as_deref() else {
            return;
        };
        match crate::messaging::prefs::settings::load(path) {
            Ok(saved) => self.receive_settings(saved),
            Err(error) => tracing::warn!(
                event = "bus.settings.load_failed",
                path = %path.display(),
                %error,
            ),
        }
    }

    /// Reconciles the displayed settings when a settings mutation command fails,
    /// without discarding newer in-flight edits on any field.
    pub(in crate::client::rooms) fn reconcile_failed_settings_command(
        &mut self,
        command: &BusCommand,
    ) {
        if matches!(
            command,
            BusCommand::SetMaxCompactionsPerAgent(_)
                | BusCommand::SetMaxCompactionsPerAgentEnabled(_)
                | BusCommand::SetIdleAgentsAlert(_)
                | BusCommand::SetIdleAgentsAlertEnabled(_)
                | BusCommand::SetIdleAlertMinutes(_)
                | BusCommand::SetIdleAlertMinutesEnabled(_)
                | BusCommand::SetDiskWarningGb(_)
                | BusCommand::SetDiskWarningGbEnabled(_)
                | BusCommand::SetDiskCriticalGb(_)
                | BusCommand::SetDiskCriticalGbEnabled(_)
                | BusCommand::SetSidebarWidth(_)
                | BusCommand::SetFeishuNotifications(_)
                | BusCommand::SetDeveloperSoundName(_)
                | BusCommand::SetDeveloperSoundEnabled(_)
        ) {
            self.refresh_settings_from_disk();
        }
    }

    /// The coordinator re-reads the shared settings each tick, so its Feishu
    /// status carries a change made by another Bus session. Mirror the live
    /// toggle unless this client's own toggle is still awaiting its result.
    pub(in crate::client::rooms) fn receive_feishu_status(
        &mut self,
        status: crate::messaging::coordinator::attention::Status,
    ) {
        let pending = self.pending.iter().any(|p| {
            p.result.is_none() && matches!(p.command, BusCommand::SetFeishuNotifications(_))
        });
        if !pending {
            self.settings.feishu_notifications = status.enabled;
        }
        self.feishu_status = status;
    }

    pub(in crate::client::rooms) fn receive_dev_focus(
        &mut self,
        room: RoomId,
        agent: Option<AgentId>,
        form_generation: Option<u64>,
    ) {
        if (self.form.is_some() || self.rename.is_some())
            && form_generation != Some(self.form_generation)
        {
            return;
        }
        if let Some(agent) = agent {
            // Show this agent's room in the sidebar without marking the
            // room history read merely because its terminal was opened.
            self.room = Some(room);
            self.open_terminal(agent);
        } else {
            self.open_room(room);
        }
    }
}
