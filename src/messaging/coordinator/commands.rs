//! Single-writer command dispatch.
use super::{
    mpsc, schema, AgentId, BusCommand as C, BusEvent, BusState, Method, Provider, ResponseResult,
    RoomId, Worker,
};
use crate::messaging::model::{PromptId, SendMode};
use crate::messaging::storage::state_store::JournalOp;

impl Worker {
    pub(super) fn command(
        &mut self,
        command: C,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let mut state = self.state.clone();
        let result = match command {
            C::CreateRoom(name) => return self.persist_new_room(state, &name, events),
            C::RenameRoom(id, name) => state.rename_room(id, &name),
            C::RenameAgent(id, name) => state.rename_agent(id, &name),
            C::DeleteRoom(id) => return self.delete_room(id, events),
            C::DeleteAgent(id) => return self.delete_agent(id, events),
            C::SelectRoom(id) => state.select_room(id),
            C::LeaveRoom => {
                state.leave_room_view();
                Ok(())
            }
            C::MarkRoomSeen(id) => state.mark_room_seen(id),
            C::SetRoomSound(id, on) => {
                state.set_room_sound(id, on).map_err(|e| e.to_string())?;
                self.record_master_sound(&state, id)?;
                Ok(())
            }
            C::SetRoomSoundName(id, name) => {
                state
                    .set_room_sound_name(id, name)
                    .map_err(|e| e.to_string())?;
                self.record_master_sound(&state, id)?;
                Ok(())
            }
            C::SetRoomHistoryFilters(id, filters) => state.set_room_history_filters(id, filters),
            C::SetAllRoomsSound(on) => {
                self.set_all_rooms_sound(Some(on), None, events)?;
                return Ok(());
            }
            C::SetAllRoomsSoundName(name) => {
                self.set_all_rooms_sound(None, Some(name), events)?;
                return Ok(());
            }
            C::SetMaxCompactionsPerAgent(limit) => {
                return self.set_max_compactions_per_agent(limit, events);
            }
            C::SetMaxCompactionsPerAgentEnabled(enabled) => {
                return self.set_max_compactions_per_agent_enabled(enabled, events);
            }
            C::SetIdleAgentsAlert(limit) => return self.set_idle_agents_alert(limit, events),
            C::SetIdleAgentsAlertEnabled(enabled) => {
                return self.set_idle_agents_alert_enabled(enabled, events);
            }
            C::SetIdleAlertMinutes(minutes) => return self.set_idle_alert_minutes(minutes, events),
            C::SetIdleAlertMinutesEnabled(enabled) => {
                return self.set_idle_alert_minutes_enabled(enabled, events);
            }
            C::SetDiskWarningGb(value) => return self.set_disk_threshold(true, value, events),
            C::SetDiskWarningGbEnabled(enabled) => {
                return self.set_disk_alert_enabled(true, enabled, events);
            }
            C::SetDiskCriticalGb(value) => return self.set_disk_threshold(false, value, events),
            C::SetDiskCriticalGbEnabled(enabled) => {
                return self.set_disk_alert_enabled(false, enabled, events);
            }
            C::SetFeishuRecipient(recipient) => {
                return self.set_feishu_recipient(recipient, events);
            }
            C::SetFeishuCliPath(path) => return self.set_feishu_cli_path(path, events),
            C::SetErrorOrchestrator(name) => return self.set_error_orchestrator(name, events),
            C::SetSidebarWidth(width) => return self.set_sidebar_width(width, events),
            C::SetFeishuNotifications(on) => return self.set_feishu_notifications(on, events),
            C::SetDeveloperSoundName(name) => return self.set_developer_sound(name, events),
            C::SetDeveloperSoundEnabled(on) => return self.set_developer_sound_enabled(on, events),
            C::SetDraftText(id, text) => {
                state.set_draft_text(id, &text).map_err(|e| e.to_string())?;
                return self.journal(state, JournalOp::DraftText { room: id, text });
            }
            C::SetRecipients(id, recipients) => state.set_draft_recipients(id, recipients),
            C::AttachFile(room, path) => {
                let home = std::env::home_dir().ok_or("Home directory unavailable")?;
                let path = crate::messaging::attachments::validate_attachment(&path, &home)
                    .map_err(|e| e.to_string())?;
                state.attach_file(room, path)
            }
            C::RemoveFile(room, path) => state.remove_file(room, &path),
            C::Submit(room, draft) | C::SubmitQueued(room, draft) => {
                return self.persist_draft_submission(room, draft, SendMode::Interrupt, None);
            }
            C::SubmitWithMode(room, draft, delivery, reply_to) => {
                return self.persist_draft_submission(room, draft, delivery, reply_to);
            }
            C::SetDetails(id, expanded) => state.set_agent_details_disclosed(id, expanded),
            C::CompleteHookSetup(id) => {
                complete_hook_setup(&mut state, id)?;
                Ok(())
            }
            C::Suggestions {
                query_id,
                input,
                directories_only,
            } => {
                let _ = events.send(BusEvent::Suggestions {
                    query_id,
                    result: crate::agents::providers::suggest::suggestions(
                        &input,
                        directories_only,
                    ),
                });
                return Ok(());
            }
            C::AddAgent(input) => return self.add_agent(input, None, events),
            C::AddOrchestrator(input, spec) => return self.add_agent(input, Some(spec), events),
            C::FocusTerminal(id) => {
                self.focus_terminal(&mut state, id, events)?;
                Ok(())
            }
            C::Control(_) | C::CallbackReady(_) | C::Shutdown => return Ok(()),
        };
        result.map_err(|e| e.to_string())?;
        self.save(state)
    }

    fn persist_new_room(
        &mut self,
        mut state: BusState,
        name: &str,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let id = state.create_room(name).map_err(|e| e.to_string())?;
        self.apply_new_room_sound(&mut state, id);
        self.save(state)?;
        let _ = events.send(BusEvent::RoomCreated {
            room: id,
            command_id: self.active_command_id,
        });
        Ok(())
    }

    fn persist_draft_submission(
        &mut self,
        room: RoomId,
        mut draft: crate::messaging::model::Draft,
        delivery: SendMode,
        reply_to: Option<PromptId>,
    ) -> Result<(), String> {
        if let Some(source) = reply_to {
            let sender = self.state.history_reply_sender(room, source);
            if draft.recipient_ids.len() != 1
                || !sender.is_some_and(|sender| draft.recipient_ids.contains(&sender))
            {
                return Err(format!(
                    "Cannot reply to room history message #{}",
                    source.0
                ));
            }
        }
        for recipient in &draft.recipient_ids {
            if let Some(error) = self.check_launch_directory(*recipient)? {
                return Err(error);
            }
        }
        let home = std::env::home_dir().ok_or("Home directory unavailable")?;
        draft.files = draft
            .files
            .iter()
            .map(|path| {
                crate::messaging::attachments::validate_attachment(
                    &path.display().to_string(),
                    &home,
                )
                .map_err(|e| e.to_string())
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.finish_claude_submissions_before_interrupt(delivery, &draft.recipient_ids);
        let now = crate::messaging::storage::io::now_ms();
        let mut state = self.state.clone();
        let queued = delivery.queue_only();
        let requests = state
            .submit_draft_exact(room, draft.clone(), now, queued, reply_to)
            .map_err(|e| e.to_string())?;
        let op = if delivery == SendMode::Interrupt {
            let interrupts = super::control_dispatch::stage_send_interrupts(&mut state, &requests)?;
            JournalOp::SubmitInterruptDraft {
                room,
                draft,
                now_ms: now,
                interrupts,
                reply_to,
            }
        } else {
            state
                .record_send_mode(&requests, delivery)
                .map_err(|e| e.to_string())?;
            JournalOp::SubmitDraft {
                room,
                draft,
                queued,
                mode: Some(delivery),
                now_ms: now,
                reply_to,
            }
        };
        self.journal(state, op)?;
        if delivery == SendMode::Interrupt {
            self.dispatch_committed_send_interrupts(&requests, now);
        }
        self.note_requests_queued(&requests);
        for id in requests {
            super::super::diagnostics::request(&self.state, id, "bus.message.queued", "persisted");
        }
        Ok(())
    }

    fn focus_terminal(
        &mut self,
        state: &mut BusState,
        id: AgentId,
        events: &mpsc::Sender<BusEvent>,
    ) -> Result<(), String> {
        let agent = state.agent(id).ok_or("Unknown agent")?;
        let target = agent
            .runtime_identity
            .pane_id
            .clone()
            .ok_or("Agent has no terminal; inspect its launch error")?;
        let result = self
            .transport
            .request(Method::PaneFocus(schema::PaneTarget { pane_id: target }))
            .map_err(|e| e.message)?;
        let ResponseResult::PaneInfo { pane } = result else {
            return Err("Unexpected focus response".into());
        };
        let _ = events.send(BusEvent::TerminalFocused {
            agent: id,
            pane_id: pane.pane_id,
        });
        state.leave_room_view();
        Ok(())
    }
}

fn complete_hook_setup(state: &mut BusState, id: AgentId) -> Result<(), String> {
    if state
        .agent(id)
        .is_some_and(|agent| agent.session_binding_invalidated)
    {
        return Err("This provider session changed; create a new Bus agent. Existing requests remain preserved.".into());
    }
    state.confirm_hook_setup(id).map_err(|e| e.to_string())?;
    if state.agent(id).is_some_and(|a| {
        (a.runtime_identity.session_id.is_some()
            || matches!(a.provider, Provider::Codex | Provider::Agy))
            && a.current_request.is_none()
    }) {
        state.set_agent_error(id, None)
    } else {
        state.set_agent_error(id,Some("Awaiting matching provider session-start hook. Trust all Bus hooks, then restart/resume normally.".into()))
    }.map_err(|e| e.to_string())
}
