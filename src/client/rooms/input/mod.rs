//! Room input and action dispatch.
mod composer;
mod forms;
mod history;
mod settings;

pub(super) use history::HistorySearch;

#[cfg(test)]
pub(super) use composer::{copy_temporary_image, save_pasted_image};

use super::{
    editor::Editor,
    forms::{provider_choices, Form, Orchestrates, PromptField, RenameTarget, ORCHESTRATES_FIELD},
    render::Action,
};
use super::{BusUi, Effect};
use crate::messaging::{
    coordinator::BusCommand,
    model::{AgentId, RoomId, RoomKind},
};
use crate::{
    client::compositor::ClientShellInput,
    protocol::keys::{host::RawInputEvent, TerminalKey},
};
use crossterm::event::{
    KeyCode, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

impl BusUi {
    pub fn input(
        &mut self,
        event: &RawInputEvent,
        ready: bool,
        outcome: &mut ClientShellInput,
    ) -> bool {
        let consumed = self.input_inner(event, ready, outcome);
        if let Some(root) = self.dashboard_pending.take() {
            outcome
                .actions
                .push(crate::client::compositor::ClientShellAction::OpenDeliveryDashboard(root));
        }
        consumed
    }

    fn input_inner(
        &mut self,
        event: &RawInputEvent,
        ready: bool,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if let RawInputEvent::Key(key) = event {
            if self.global_room_key(key, event, outcome) {
                return true;
            }
        }
        if self.deletion_input(event) {
            outcome.repaint = true;
            return true;
        }
        if self.quitting.is_some()
            && matches!(
                event,
                RawInputEvent::Key(_)
                    | RawInputEvent::Text(_)
                    | RawInputEvent::Paste(_)
                    | RawInputEvent::Mouse(_)
            )
        {
            return true;
        }

        if let RawInputEvent::Mouse(mouse) = event {
            if let Some(consumed) = self.room_mouse(mouse, ready, outcome) {
                return consumed;
            }
        }
        if self.terminal.is_some() && self.form.is_none() && self.rename.is_none() {
            return matches!(
                event,
                RawInputEvent::Key(_)
                    | RawInputEvent::Text(_)
                    | RawInputEvent::Paste(_)
                    | RawInputEvent::Mouse(_)
            ) && !ready;
        }
        self.edit_room_event(event, outcome)
    }

    fn global_room_key(
        &mut self,
        key: &TerminalKey,
        event: &RawInputEvent,
        outcome: &mut ClientShellInput,
    ) -> bool {
        // Ctrl+C never quits Bus. A focused agent terminal receives it
        // unchanged below so the developer can interrupt the agent; the room
        // composer clears its draft; everywhere else it does nothing.
        let interrupt =
            matches!(key.code, KeyCode::Char('c' | 'C')) && key.modifiers == KeyModifiers::CONTROL;
        if interrupt && !self.terminal_has_focus() {
            if key.kind != KeyEventKind::Release && self.clear_composer() {
                outcome.repaint = true;
            }
            return true;
        }
        let restart =
            matches!(key.code, KeyCode::Char('r' | 'R')) && key.modifiers == KeyModifiers::CONTROL;
        if restart {
            if key.kind == KeyEventKind::Press && self.quitting.is_none() {
                self.flush_all_drafts();
                outcome
                    .actions
                    .push(crate::client::compositor::ClientShellAction::RestartBus);
            }
            return true;
        }
        let quit =
            matches!(key.code, KeyCode::Char('q' | 'Q')) && key.modifiers == KeyModifiers::CONTROL;
        if quit {
            if key.kind == KeyEventKind::Press {
                if self
                    .force_exit_until
                    .is_some_and(|until| std::time::Instant::now() < until)
                {
                    tracing::warn!(
                        event = "bus.quit.forced",
                        pending_count = self.pending.len(),
                        failed_count = self.failed.len(),
                        last_command_id = self.snapshot.last_command_id,
                        "Force quit confirmed; unsaved edits may be lost"
                    );
                    outcome.detach = true;
                } else {
                    self.request_quit();
                    outcome.repaint = true;
                }
            }
            return true;
        }
        if self.deletion.is_some() {
            let _ = self.deletion_input(event);
            outcome.repaint = true;
            return true;
        }
        if key.code == KeyCode::F(6) {
            if let Some(room) = self.room {
                self.open_room(room);
            }
            outcome.repaint = true;
            return true;
        }
        if key.code == KeyCode::F(2) && self.form.is_none() && self.rename.is_none() {
            if let Some(agent) = self.terminal {
                self.start_rename(RenameTarget::Agent(agent));
            } else if let Some(room) = self.room {
                self.start_rename(RenameTarget::Room(room));
            }
            outcome.repaint = true;
            return true;
        }
        false
    }

    fn room_mouse(
        &mut self,
        mouse: &MouseEvent,
        ready: bool,
        outcome: &mut ClientShellInput,
    ) -> Option<bool> {
        let hit = self.view.hit_at(mouse.column, mouse.row).cloned();
        if mouse.kind == MouseEventKind::Moved {
            let detail = self.view.file_path_at(mouse.column, mouse.row);
            self.detail_at = (mouse.column, mouse.row);
            if self.detail_path != detail {
                self.detail_path = detail;
                outcome.repaint = true;
            }
        }
        if self.delivery_menu.is_some() {
            if mouse.kind == MouseEventKind::Down(MouseButton::Left)
                && !matches!(hit, Some(Action::DeliveryMode | Action::ChooseDelivery(_)))
            {
                self.delivery_menu = None;
                outcome.repaint = true;
            }
            if self.view.picker.contains((mouse.column, mouse.row).into())
                && !matches!(hit, Some(Action::ChooseDelivery(_)))
            {
                return Some(true);
            }
        }
        if self.recipient_menu
            && self.view.picker.contains((mouse.column, mouse.row).into())
            && matches!(
                mouse.kind,
                MouseEventKind::Down(_) | MouseEventKind::Drag(_) | MouseEventKind::Up(_)
            )
            && !matches!(hit, Some(Action::Recipient(_)))
        {
            return Some(true);
        }
        if self.selection_mouse(mouse, hit.as_ref(), outcome) {
            outcome.repaint = true;
            return Some(true);
        }
        if mouse.kind == MouseEventKind::Down(MouseButton::Left) {
            if let Some(action) = hit {
                let double = self.last_click.as_ref().is_some_and(|(last, time)| {
                    *last == action && time.elapsed() < std::time::Duration::from_millis(400)
                });
                self.last_click = Some((action.clone(), std::time::Instant::now()));
                if double {
                    match action {
                        Action::Room(room) if !self.is_master_room(room) => {
                            self.start_rename(RenameTarget::Room(room));
                        }
                        Action::Agent(agent) => self.start_rename(RenameTarget::Agent(agent)),
                        _ => self.action(action),
                    }
                } else {
                    self.action(action);
                }
                outcome.repaint = true;
                return Some(true);
            }
        }
        if matches!(
            mouse.kind,
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp
        ) {
            return Some(self.scroll_room_mouse(mouse, ready, outcome));
        }
        if mouse.column < self.view.sidebar.right() {
            return Some(true);
        }
        None
    }

    fn scroll_overlay_mouse(&mut self, mouse: &MouseEvent, outcome: &mut ClientShellInput) -> bool {
        if matches!(self.form, Some(Form::Help { .. })) && mouse.column >= self.view.sidebar.right()
        {
            self.scroll_help(mouse.kind == MouseEventKind::ScrollDown, 3);
            outcome.repaint = true;
            return true;
        }
        if matches!(self.form, Some(Form::Settings)) && mouse.column >= self.view.sidebar.right() {
            self.settings_scroll = if mouse.kind == MouseEventKind::ScrollDown {
                (self.settings_scroll + 3).min(self.view.settings_max_scroll)
            } else {
                self.settings_scroll.saturating_sub(3)
            };
            outcome.repaint = true;
            return true;
        }
        if self.view.picker.contains((mouse.column, mouse.row).into()) {
            if !self.recipient_menu {
                return true;
            }
            let count = self
                .room
                .map_or(0, |room| self.snapshot.state.room_recipients(room).count());
            let index = self.recipient_index.unwrap_or(0);
            self.recipient_index = Some(if mouse.kind == MouseEventKind::ScrollDown {
                index.saturating_add(3).min(count)
            } else {
                index.saturating_sub(3).min(count)
            });
            outcome.repaint = true;
            return true;
        }
        if self.terminal.is_none()
            && self.form.is_none()
            && self
                .view
                .recipient_bar
                .contains((mouse.column, mouse.row).into())
        {
            self.recipient_scroll = if mouse.kind == MouseEventKind::ScrollDown {
                self.recipient_scroll
                    .saturating_add(3)
                    .min(self.view.recipient_max_scroll)
            } else {
                self.recipient_scroll.saturating_sub(3)
            };
            outcome.repaint = true;
            return true;
        }
        if self.terminal.is_none()
            && !self.recipient_menu
            && self
                .view
                .composer
                .contains((mouse.column, mouse.row).into())
        {
            self.scroll_composer(mouse.kind == MouseEventKind::ScrollDown, 3);
            outcome.repaint = true;
            return true;
        }
        false
    }

    fn scroll_room_mouse(
        &mut self,
        mouse: &MouseEvent,
        ready: bool,
        outcome: &mut ClientShellInput,
    ) -> bool {
        if self.scroll_overlay_mouse(mouse, outcome) {
            return true;
        }
        let file_row = self.view.files.contains((mouse.column, mouse.row).into());
        let history_row = self.view.history.contains((mouse.column, mouse.row).into());
        if file_row {
            self.detail_path = None;
        }
        let (scroll, maximum) = if mouse.column < self.view.sidebar.right() {
            (&mut self.sidebar_scroll, self.view.sidebar_max_scroll)
        } else if file_row {
            (&mut self.file_scroll, usize::MAX)
        } else if history_row {
            (&mut self.main_scroll, self.view.history_max_scroll)
        } else if self.terminal.is_none() || self.form.is_some() {
            return true;
        } else {
            return !ready;
        };
        let step = if file_row || history_row { 1 } else { 3 };
        *scroll = if mouse.kind == MouseEventKind::ScrollDown {
            scroll.saturating_add(step).min(maximum)
        } else {
            scroll.saturating_sub(step)
        };
        if history_row {
            self.history_follow_tail = self.main_scroll == self.view.history_max_scroll;
        }
        outcome.repaint = true;
        true
    }

    fn edit_room_event(&mut self, event: &RawInputEvent, outcome: &mut ClientShellInput) -> bool {
        match event {
            RawInputEvent::Text(_) | RawInputEvent::Paste(_) if self.delivery_menu.is_some() => {
                return true;
            }
            RawInputEvent::Text(text) => {
                self.insert(text.as_str());
                self.keep_focused_selection(None);
            }
            RawInputEvent::Paste(text) => {
                self.paste_room_text(text);
                self.keep_focused_selection(None);
            }
            RawInputEvent::Key(key) => {
                if self.room_editor_key(key, outcome) {
                    return true;
                }
            }
            RawInputEvent::Mouse(_) => {}
            _ => return false,
        }
        outcome.repaint = true;
        true
    }

    fn paste_room_text(&mut self, text: &str) {
        if self.form.is_none() && self.rename.is_none() {
            let paths = crate::messaging::attachments::parse_path_tokens(text)
                .ok()
                .filter(|paths| {
                    text.trim() != "/help"
                        && !paths.is_empty()
                        && paths
                            .iter()
                            .all(|p| p.starts_with('/') || p.starts_with("~/"))
                });
            if let (Some(room), Some(paths)) = (self.room, paths) {
                self.attach_paths(room, paths);
            } else {
                self.insert(text);
            }
        } else {
            self.insert(text);
        }
    }

    fn room_editor_key(&mut self, key: &TerminalKey, outcome: &mut ClientShellInput) -> bool {
        if key.kind == KeyEventKind::Release {
            return true;
        }
        // Terminals that forward Cmd+C can copy the selection again.
        if matches!(key.code, KeyCode::Char('c' | 'C')) && key.modifiers == KeyModifiers::SUPER {
            if let Some(text) = self.selected_text() {
                outcome.actions.push(
                    crate::client::compositor::ClientShellAction::ClipboardWrite(text.into_bytes()),
                );
            }
            return true;
        }
        if matches!(key.code, KeyCode::Char('g' | 'G'))
            && key.modifiers == KeyModifiers::CONTROL
            && self.form.is_none()
            && self.rename.is_none()
            && self.terminal.is_none()
            && self.delivery_menu.is_none()
        {
            outcome
                .actions
                .push(crate::client::compositor::ClientShellAction::EditComposer);
            outcome.repaint = true;
            return true;
        }
        // Enhanced terminals can report the base key plus its shifted
        // symbol separately (e.g. 2 + Shift with an alternate @).
        let code = if key.modifiers.contains(KeyModifiers::SHIFT)
            && matches!(key.code, KeyCode::Char(_))
        {
            key.shifted_codepoint
                .and_then(char::from_u32)
                .map(KeyCode::Char)
                .unwrap_or(key.code)
        } else {
            key.code
        };
        self.key(code, key.modifiers);
        self.keep_focused_selection(Some(key.code));
        false
    }

    /// An agent terminal is open with no Bus overlay taking its keys.
    fn terminal_has_focus(&self) -> bool {
        self.terminal.is_some()
            && self.deletion.is_none()
            && self.form.is_none()
            && self.rename.is_none()
    }
    pub fn terminal_ready(&self, pane: Option<&str>) -> bool {
        self.terminal.is_some()
            && self.deletion.is_none()
            && self.form.is_none()
            && self.rename.is_none()
            && self
                .target_pane
                .as_deref()
                .is_some_and(|target| Some(target) == pane)
    }

    pub fn open_terminal(&mut self, agent: AgentId) {
        self.flush_all_drafts();
        self.clear_selection();
        self.terminal = Some(agent);
        self.terminal_navigation = self.terminal_navigation.wrapping_add(1);
        // The coordinator already knows this terminal. Do not hide its retained surface
        // while LeaveRoom, background polling and the native focus round-trip finish.
        self.target_pane = self
            .snapshot
            .state
            .agent(agent)
            .and_then(|agent| agent.runtime_identity.pane_id.clone());
        self.native_focus_pending = self.target_pane.is_some();
        self.pending.retain(|pending| {
            pending.enqueued || !matches!(pending.command, BusCommand::FocusTerminal(_))
        });
        self.clear_form();
        self.rename = None;
        self.recipient_menu = false;
        self.delivery_menu = None;
        self.queue(BusCommand::LeaveRoom, Effect::None);
        if self.target_pane.is_none() {
            // A newly created agent may precede the snapshot carrying its identity.
            self.queue(BusCommand::FocusTerminal(agent), Effect::None);
        }
    }
    pub fn open_room(&mut self, room: RoomId) {
        self.clear_selection();
        if let Some(row) = super::render::sidebar_room_row(&self.snapshot.state, room, Some(room))
            .filter(|_| self.view.sidebar_body.height > 0)
        {
            let capacity = usize::from(self.view.sidebar_body.height.max(1));
            let end = row + capacity.min(2);
            if row < self.sidebar_scroll {
                self.sidebar_scroll = row;
            } else if end > self.sidebar_scroll + capacity {
                self.sidebar_scroll = end - capacity;
            }
        }
        self.file_scroll = 0;
        self.detail_path = None;
        // Recall restores its saved draft into the current room, so close it
        // while that is still the room it came from, before flushing drafts.
        if self.room != Some(room) {
            self.cancel_search();
        }
        self.flush_all_drafts();
        self.room = Some(room);
        self.terminal = None;
        self.target_pane = None;
        self.native_focus_pending = false;
        self.clear_form();
        self.rename = None;
        self.recipient_menu = false;
        self.delivery_menu = None;
        self.main_scroll = 0;
        self.history_follow_tail = true;
        self.recipient_scroll = 0;
        self.recipient_index = Some(0);
        self.queue(BusCommand::SelectRoom(room), Effect::None);
    }
    pub(super) fn is_master_room(&self, room: RoomId) -> bool {
        self.snapshot
            .state
            .room(room)
            .is_some_and(|room| room.kind == RoomKind::Master)
    }
    fn open_agent_form(&mut self) {
        let master = self.room.is_some_and(|room| self.is_master_room(room));
        let provider_choices = provider_choices(master);
        self.open_form(Form::Agent {
            name: Editor::default(),
            provider: None,
            provider_cursor: provider_choices[0],
            provider_choices,
            cwd: Editor::new("~/".into()),
            args: Box::new(Editor::default()),
            field: 0,
            // Starts on the first work room without an orchestrator.
            orchestrates: master
                .then(|| Orchestrates(self.orchestratable_rooms().first().copied())),
            prompt: master.then(|| {
                Box::new(PromptField {
                    editor: Editor::default(),
                    filled: String::new(),
                })
            }),
        });
        self.refill_orchestrator_prompt();
    }

    fn open_sound_settings(&mut self) {
        self.refresh_alert_settings_from_disk();
        self.settings_field = 0;
        self.settings_scroll = 0;
        if self.system_sounds.is_none() {
            self.system_sounds = Some(
                crate::platform::sound::system_sounds()
                    .into_iter()
                    .map(|sound| sound.name)
                    .collect(),
            );
        }
        self.open_form(Form::Settings);
    }

    fn remove_room_file(&mut self, path: std::path::PathBuf) {
        if let Some(room) = self.room {
            let before = self.failed.len();
            self.failed.retain(|p| !matches!(&p.command,BusCommand::AttachFile(id,input) if *id==room && super::drafts::attachment_path(input)==path));
            if before != self.failed.len() {
                self.error = None;
                return;
            }
            self.queue(BusCommand::RemoveFile(room, path), Effect::Files(room));
        }
    }

    fn focus_sound_setting(&mut self, target: super::render::SoundTarget) {
        if target == super::render::SoundTarget::Developer {
            self.settings_field = self.developer_sound_field();
            return;
        }
        if let Some(index) = self
            .sound_settings_targets()
            .iter()
            .position(|t| *t == target)
        {
            self.settings_field = self.room_sound_field(index);
        }
    }

    fn cycle_orchestrates_setting(&mut self) {
        if let Some(Form::Agent { field, .. }) = &mut self.form {
            *field = ORCHESTRATES_FIELD;
        }
        self.cycle_orchestrates(true);
    }

    pub(super) fn action(&mut self, action: Action) {
        match action {
            Action::Delete(target) => self.start_delete(target),
            Action::CancelDelete => self.cancel_delete(),
            Action::ConfirmDelete => self.confirm_delete(),
            Action::ScrollFiles(forward) => self.scroll_files(forward),
            Action::Room(room) => self.open_room(room),
            Action::Agent(agent) => self.open_terminal(agent),
            Action::NewRoom => self.open_form(Form::Room(Editor::default())),
            Action::NewAgent => self.open_agent_form(),
            Action::ReviewAgentSetup(id) if self.form.is_none() => self.review_agent_setup(id),
            Action::ReviewAgentSetup(_) => {}
            Action::DismissProvisionalAgent(id) => self.dismiss_provisional_agent(id),
            Action::Orchestrates => self.cycle_orchestrates_setting(),
            Action::Composer => {
                self.recipient_menu = false;
            }
            Action::Reply(source, sender) => self.start_history_reply(source, sender),
            Action::Search => {}
            Action::ToggleToYou => self.toggle_history_filter(true),
            Action::ToggleFromYou => self.toggle_history_filter(false),
            Action::DeliveryMode => {
                self.recipient_menu = false;
                self.delivery_menu = if self.delivery_menu.is_none() {
                    self.room
                        .and_then(|room| self.locals.get(&room))
                        .map(|local| local.delivery)
                } else {
                    None
                };
                self.last_esc = None;
            }
            Action::ChooseDelivery(mode) => {
                if let Some(local) = self.room.and_then(|room| self.locals.get_mut(&room)) {
                    local.delivery = mode;
                }
                self.delivery_menu = None;
            }
            Action::Recipients => {
                self.recipient_menu = !self.recipient_menu;
                if self.recipient_menu {
                    self.recipient_index.get_or_insert(0);
                }
            }
            Action::Recipient(id) => self.toggle_recipient(id),
            Action::Files => self.open_form(Form::Files(Editor::new("~/".into()))),
            Action::RemoveFile(path) => self.remove_room_file(path),
            // Opening needs the client shell; `room_mouse` handles the click.
            Action::OpenFile(_) => {}
            Action::Details(agent) => {
                if let Some(a) = self.snapshot.state.agent(agent) {
                    self.queue(
                        BusCommand::SetDetails(agent, !a.details_disclosed),
                        Effect::None,
                    );
                }
            }
            Action::Field(index) => {
                if let Some(Form::Agent { field, .. }) = &mut self.form {
                    *field = index;
                }
                self.query_paths();
            }
            Action::Provider(kind) => {
                if let Some(Form::Agent {
                    provider,
                    provider_cursor,
                    field,
                    ..
                }) = &mut self.form
                {
                    *provider = Some(kind);
                    *provider_cursor = kind;
                    *field = 2;
                }
                self.query_paths();
            }
            Action::Suggestion(index) => {
                self.suggestions.selected = index;
                self.complete_path();
            }
            Action::Settings => self.open_sound_settings(),
            Action::ToggleSound(target) => {
                self.focus_sound_setting(target);
                self.toggle_sound(target);
            }
            Action::CycleSound(target, forward) => {
                self.focus_sound_setting(target);
                self.cycle_sound(target, forward);
            }
            Action::ToggleColorBlindMode => self.toggle_color_blind_mode(),
            Action::TogglePerfOverlay => self.toggle_perf_overlay(),
            Action::OpenErrorOrchestrator => self.open_error_orchestrator(),
            Action::OpenDeliveryDashboard => self.request_delivery_dashboard(),
            Action::ChooseErrorOrchestrator(id) => self.choose_error_orchestrator(id),
            Action::EditFeishuRecipient => self.open_feishu_setting(false),
            Action::EditFeishuCli => self.open_feishu_setting(true),
            Action::ToggleFeishuNotifications => self.toggle_feishu_notifications(),
            Action::ToggleMaxCompactionsPerAgent => self.toggle_compaction_limit(),
            Action::AdjustCompactionLimit(forward) => self.adjust_compaction_limit(forward),
            Action::ToggleIdleAgentsAlert => self.toggle_idle_agents_alert(),
            Action::AdjustIdleAgentsAlert(up) => self.adjust_idle_agents_alert(up),
            Action::ToggleIdleAlertMinutes => self.toggle_idle_alert_minutes(),
            Action::AdjustIdleAlertMinutes(up) => self.adjust_idle_alert_minutes(up),
            Action::ToggleDiskWarningGb => self.toggle_disk_threshold(true),
            Action::AdjustDiskWarningGb(up) => self.adjust_disk_threshold(true, up),
            Action::ToggleDiskCriticalGb => self.toggle_disk_threshold(false),
            Action::AdjustDiskCriticalGb(up) => self.adjust_disk_threshold(false, up),
            Action::AdjustSidebarWidth(wider) => self.adjust_sidebar_width(wider),
            Action::Cancel => {
                if matches!(self.form, Some(Form::ErrorOrchestrator { .. })) {
                    self.set_form(Form::Settings);
                    return;
                }
                if let Some(Form::Consent { command_id, .. }) = self.form {
                    self.agent_creations.remove(&command_id);
                }
                if let Some(room) = self.room {
                    self.open_room(room);
                } else {
                    self.clear_form();
                }
            }
            Action::Add => self.add(),
        }
    }

    fn scroll_files(&mut self, forward: bool) {
        self.file_scroll = if forward {
            self.file_scroll.saturating_add(1)
        } else {
            self.file_scroll.saturating_sub(1)
        };
        self.detail_path = None;
    }
}
