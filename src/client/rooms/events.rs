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

    /// Re-reads the five AGENTS & DISK alert settings from the shared file,
    /// preserving any field with an in-flight command and leaving unrelated
    /// session-only choices (such as color blind mode after a failed save) untouched.
    pub(in crate::client::rooms) fn refresh_alert_settings_from_disk(&mut self) {
        let Some(path) = self.settings_path.as_deref() else {
            return;
        };
        let saved = match crate::messaging::prefs::settings::load(path) {
            Ok(saved) => saved,
            Err(error) => {
                tracing::warn!(
                    event = "bus.settings.load_failed",
                    path = %path.display(),
                    %error,
                );
                return;
            }
        };
        let pending = |is: fn(&BusCommand) -> bool| {
            self.pending
                .iter()
                .any(|p| p.result.is_none() && is(&p.command))
        };
        if !pending(|command| matches!(command, BusCommand::SetMaxCompactionsPerAgent(_))) {
            self.settings.max_compactions_per_agent = saved.max_compactions_per_agent;
        }
        if !pending(|command| matches!(command, BusCommand::SetMaxCompactionsPerAgentEnabled(_))) {
            self.settings.max_compactions_per_agent_enabled =
                saved.max_compactions_per_agent_enabled;
        }
        if !pending(|command| matches!(command, BusCommand::SetIdleAgentsAlert(_))) {
            self.settings.idle_agents_alert = saved.idle_agents_alert;
        }
        if !pending(|command| matches!(command, BusCommand::SetIdleAgentsAlertEnabled(_))) {
            self.settings.idle_agents_alert_enabled = saved.idle_agents_alert_enabled;
        }
        if !pending(|command| matches!(command, BusCommand::SetIdleAlertMinutes(_))) {
            self.settings.idle_alert_minutes = saved.idle_alert_minutes;
        }
        if !pending(|command| matches!(command, BusCommand::SetIdleAlertMinutesEnabled(_))) {
            self.settings.idle_alert_minutes_enabled = saved.idle_alert_minutes_enabled;
        }
        if !pending(|command| matches!(command, BusCommand::SetDiskWarningGb(_))) {
            self.settings.disk_warning_gb = saved.disk_warning_gb;
        }
        if !pending(|command| matches!(command, BusCommand::SetDiskWarningGbEnabled(_))) {
            self.settings.disk_warning_gb_enabled = saved.disk_warning_gb_enabled;
        }
        if !pending(|command| matches!(command, BusCommand::SetDiskCriticalGb(_))) {
            self.settings.disk_critical_gb = saved.disk_critical_gb;
        }
        if !pending(|command| matches!(command, BusCommand::SetDiskCriticalGbEnabled(_))) {
            self.settings.disk_critical_gb_enabled = saved.disk_critical_gb_enabled;
        }
    }

    /// Reconciles the displayed alert settings when an alert setting command fails,
    /// without discarding newer in-flight edits or unrelated session-only preferences.
    pub(in crate::client::rooms) fn reconcile_failed_alert_settings_command(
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
        ) {
            self.refresh_alert_settings_from_disk();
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
