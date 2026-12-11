//! Form editing, orchestrator choices, path completion and submission.
use super::super::{
    editor::Editor,
    forms::{Form, Rename, RenameTarget, ORCHESTRATES_FIELD, PROMPT_FIELD},
    render::Action,
    BusUi, Effect,
};
use crate::messaging::{
    coordinator::{agents::AddAgent, BusCommand},
    model::{ModelError, RoomId, RoomKind},
    orchestration::OrchestratorSpec,
};
use crossterm::event::{KeyCode, KeyModifiers};

impl BusUi {
    /// The work rooms a new orchestrator can take: each work room has at most one.
    pub(super) fn orchestratable_rooms(&self) -> Vec<RoomId> {
        let state = &self.snapshot.state;
        state
            .rooms()
            .filter(|room| {
                room.kind == RoomKind::Work
                    && !room.deletion_pending
                    && state.orchestrator_of(room.id).is_none()
            })
            .map(|room| room.id)
            .collect()
    }

    /// Steps the new orchestrator's room through the work rooms without one.
    /// There is no "no room" choice: an orchestrator exists only for its room.
    pub(super) fn cycle_orchestrates(&mut self, forward: bool) {
        let choices = self.orchestratable_rooms();
        if let Some(Form::Agent {
            orchestrates: Some(choice),
            ..
        }) = &mut self.form
        {
            choice.0 = match choice.0.and_then(|c| choices.iter().position(|r| *r == c)) {
                _ if choices.is_empty() => None,
                None => Some(choices[0]),
                Some(index) => Some(
                    choices[if forward {
                        (index + 1) % choices.len()
                    } else {
                        (index + choices.len() - 1) % choices.len()
                    }],
                ),
            };
        }
        self.refill_orchestrator_prompt();
    }

    pub(in crate::client::rooms) fn start_rename(&mut self, target: RenameTarget) {
        self.delivery_menu = None;
        if let RenameTarget::Room(id) = &target {
            if self.is_master_room(*id) {
                let error = ModelError::MasterRoomFixed.to_string();
                tracing::warn!(
                    event = "bus.room.rename_refused",
                    room_id = id.0,
                    room = "MASTER",
                    %error,
                );
                return;
            }
        }
        let name = match target {
            RenameTarget::Room(id) => self.snapshot.state.room(id).map(|r| r.name.clone()),
            RenameTarget::Agent(id) => self.snapshot.state.agent(id).map(|a| a.name.clone()),
        };
        if let Some(name) = name {
            // Same contract as set_form: a focus stamped earlier no longer matches.
            self.form_generation = self.form_generation.wrapping_add(1);
            crate::messaging::coordinator::publish_form_generation(self.form_generation);
            self.rename = Some(Rename {
                target,
                editor: Editor::new(name),
                error: None,
            });
        }
    }

    pub(in crate::client::rooms) fn set_form(&mut self, form: Form) {
        self.delivery_menu = None;
        self.form_generation = self.form_generation.wrapping_add(1);
        crate::messaging::coordinator::publish_form_generation(self.form_generation);
        self.form = Some(form);
        self.agent_form_error = None;
    }

    pub(in crate::client::rooms) fn clear_form(&mut self) {
        if self.form.is_some() {
            self.form_generation = self.form_generation.wrapping_add(1);
            crate::messaging::coordinator::publish_form_generation(self.form_generation);
        }
        self.form = None;
        self.agent_form_error = None;
    }

    pub(in crate::client::rooms) fn open_form(&mut self, form: Form) {
        self.flush_all_drafts();
        self.clear_selection();
        self.set_form(form);
        self.terminal = None;
        self.recipient_menu = false;
        self.queue(BusCommand::LeaveRoom, Effect::None);
        self.query_paths();
    }

    pub(super) fn form_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        if code == KeyCode::Esc {
            self.action(Action::Cancel);
            return;
        }
        if matches!(self.form, Some(Form::ErrorOrchestrator { .. })) {
            self.error_orchestrator_key(code);
            return;
        }
        if matches!(self.form, Some(Form::Settings)) {
            self.settings_form_key(code);
            return;
        }
        if matches!(self.form, Some(Form::Help { .. })) {
            self.help_form_key(code);
            return;
        }
        // Up/Down are the only directory-list navigation. They move the highlight
        // and leave the typed path and the focused field alone.
        if matches!(code, KeyCode::Up | KeyCode::Down) && !self.suggestions.entries.is_empty() {
            self.suggestions.selected = if code == KeyCode::Up {
                self.suggestions.selected.saturating_sub(1)
            } else {
                (self.suggestions.selected + 1).min(self.suggestions.entries.len() - 1)
            };
            return;
        }
        if self.agent_choice_key(code) {
            return;
        }
        // The system prompt is multi-line: Enter adds a line, Ctrl+Enter adds the agent.
        if code == KeyCode::Enter
            && !modifiers.contains(KeyModifiers::CONTROL)
            && matches!(
                self.form,
                Some(Form::Agent {
                    field: PROMPT_FIELD,
                    ..
                })
            )
        {
            self.insert("\n");
            return;
        }
        // Enter activates Add from every other agent field, including PWD while
        // its suggestions are open and Additional launch args. The typed directory
        // is submitted; the highlight is not taken.
        if code == KeyCode::Enter && matches!(self.form, Some(Form::Agent { .. })) {
            self.add();
            return;
        }
        // Tab and Shift+Tab only move focus, including while PWD suggestions are open.
        if matches!(self.form, Some(Form::Agent { .. }))
            && matches!(code, KeyCode::Tab | KeyCode::BackTab)
        {
            self.cycle_agent_field(code == KeyCode::BackTab);
            return;
        }
        // The file picker still completes the highlighted path on Tab or Enter.
        if matches!(code, KeyCode::Tab | KeyCode::Enter) && !self.suggestions.entries.is_empty() {
            self.complete_path();
            return;
        }
        if code == KeyCode::Enter {
            self.add();
            return;
        }
        if code == KeyCode::Tab || code == KeyCode::BackTab {
            return;
        }
        if let KeyCode::Char(c) = code {
            if !modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER)
            {
                self.insert(&c.to_string());
                return;
            }
        }
        // Modified letters are editing chords (Alt+B/F/D, Ctrl+W) or no-ops.
        let edited = self
            .form
            .as_mut()
            .and_then(Form::editor_mut)
            .is_some_and(|editor| {
                let before = editor.cursor;
                editor.key(code, modifiers) || editor.cursor != before
            });
        if edited || !matches!(code, KeyCode::Char(_)) {
            self.refill_orchestrator_prompt();
            self.query_paths();
        }
    }

    fn settings_form_key(&mut self, code: KeyCode) {
        let targets = self.sound_settings_targets();
        match code {
            KeyCode::Up => self.settings_field = self.settings_field.saturating_sub(1),
            KeyCode::Down => {
                let last = self
                    .perf_overlay_field()
                    .unwrap_or_else(|| self.feishu_field() + 2);
                self.settings_field = (self.settings_field + 1).min(last);
            }
            // Enter alone toggles (Space is deliberately inert in Settings).
            KeyCode::Enter => match self.settings_field {
                0 => self.toggle_color_blind_mode(),
                field if field == self.compaction_field() => self.toggle_compaction_limit(),
                field if field == self.idle_agents_field() => self.toggle_idle_agents_alert(),
                field if field == self.idle_alert_minutes_field() => {
                    self.toggle_idle_alert_minutes()
                }
                field if field == self.disk_warning_field() => self.toggle_disk_threshold(true),
                field if field == self.disk_critical_field() => self.toggle_disk_threshold(false),
                field if field == self.feishu_field() + 1 => self.open_feishu_setting(false),
                field if field == self.feishu_field() + 2 => self.open_feishu_setting(true),
                field if field == self.feishu_field() => self.toggle_feishu_notifications(),
                field if field == self.developer_sound_field() => {
                    self.toggle_sound(super::super::render::SoundTarget::Developer)
                }
                field if Some(field) == self.error_orchestrator_field() => {
                    self.open_error_orchestrator()
                }
                field if Some(field) == self.perf_overlay_field() => self.toggle_perf_overlay(),
                field if Some(field) == self.dashboard_field() => self.request_delivery_dashboard(),
                field => {
                    if let Some(target) = field
                        .checked_sub(self.room_sound_field(0))
                        .and_then(|index| targets.get(index))
                    {
                        self.toggle_sound(*target);
                    }
                }
            },
            KeyCode::Left | KeyCode::Right => {
                if self.settings_field == self.compaction_field() {
                    self.adjust_compaction_limit(code == KeyCode::Right);
                } else if self.settings_field == self.idle_agents_field() {
                    self.adjust_idle_agents_alert(code == KeyCode::Right);
                } else if self.settings_field == self.idle_alert_minutes_field() {
                    self.adjust_idle_alert_minutes(code == KeyCode::Right);
                } else if self.settings_field == self.disk_warning_field() {
                    self.adjust_disk_threshold(true, code == KeyCode::Right);
                } else if self.settings_field == self.disk_critical_field() {
                    self.adjust_disk_threshold(false, code == KeyCode::Right);
                } else if self.settings_field == self.sidebar_width_field() {
                    self.adjust_sidebar_width(code == KeyCode::Right);
                } else if self.settings_field == self.developer_sound_field() {
                    self.cycle_sound(
                        super::super::render::SoundTarget::Developer,
                        code == KeyCode::Right,
                    );
                } else if let Some(target) = self
                    .settings_field
                    .checked_sub(self.room_sound_field(0))
                    .and_then(|i| targets.get(i))
                {
                    self.cycle_sound(*target, code == KeyCode::Right);
                }
            }
            _ => {}
        }
        self.reveal_settings_field();
    }

    fn help_form_key(&mut self, code: KeyCode) {
        match code {
            KeyCode::Enter => self.action(Action::Cancel),
            KeyCode::Up | KeyCode::Down => self.scroll_help(code == KeyCode::Down, 1),
            KeyCode::PageUp | KeyCode::PageDown => self.scroll_help(
                code == KeyCode::PageDown,
                usize::from(self.view.help.height.saturating_sub(1).max(1)),
            ),
            KeyCode::Home | KeyCode::End => self.scroll_help(code == KeyCode::End, usize::MAX),
            _ => {}
        }
    }

    fn agent_choice_key(&mut self, code: KeyCode) -> bool {
        if matches!(self.form, Some(Form::Agent { field: 1, .. }))
            && matches!(
                code,
                KeyCode::Left
                    | KeyCode::Right
                    | KeyCode::Up
                    | KeyCode::Down
                    | KeyCode::Char(' ')
                    | KeyCode::Enter
            )
        {
            if let Some(Form::Agent {
                provider,
                provider_cursor,
                field,
                provider_choices: choices,
                ..
            }) = &mut self.form
            {
                let index = choices
                    .iter()
                    .position(|choice| choice == provider_cursor)
                    .unwrap_or(0);
                match code {
                    KeyCode::Left | KeyCode::Up => {
                        *provider_cursor = choices[(index + choices.len() - 1) % choices.len()];
                    }
                    KeyCode::Right | KeyCode::Down => {
                        *provider_cursor = choices[(index + 1) % choices.len()];
                    }
                    KeyCode::Char(' ') | KeyCode::Enter => {
                        *provider = Some(*provider_cursor);
                        *field = 2;
                    }
                    _ => unreachable!(),
                }
            }
            self.query_paths();
            return true;
        }
        if matches!(
            self.form,
            Some(Form::Agent {
                field: ORCHESTRATES_FIELD,
                ..
            })
        ) && matches!(
            code,
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Char(' ')
        ) {
            self.cycle_orchestrates(matches!(
                code,
                KeyCode::Right | KeyCode::Down | KeyCode::Char(' ')
            ));
            return true;
        }
        false
    }

    fn cycle_agent_field(&mut self, backward: bool) {
        let count = self.form.as_ref().map_or(0, Form::agent_field_count);
        if let Some(Form::Agent { field, .. }) = &mut self.form {
            if count == 0 {
                return;
            }
            *field = if backward {
                (*field + count - 1) % count
            } else {
                (*field + 1) % count
            };
        }
        self.query_paths();
    }

    pub(super) fn query_paths(&mut self) {
        self.suggestions.entries.clear();
        self.suggestions.query_id += 1;
        if let Some((input, directories_only)) = self.form.as_ref().and_then(Form::path_query) {
            let query_id = self.suggestions.query_id;
            self.queue(
                BusCommand::Suggestions {
                    query_id,
                    input,
                    directories_only,
                },
                Effect::None,
            );
        }
    }

    pub(super) fn complete_path(&mut self) {
        let Some(entry) = self
            .suggestions
            .entries
            .get(self.suggestions.selected)
            .cloned()
        else {
            return;
        };
        if !entry.is_directory && matches!(self.form, Some(Form::Files(_))) {
            if let Some(room) = self.room {
                self.attach_paths(room, vec![entry.path.display().to_string()]);
                self.open_room(room);
            }
            return;
        }
        if let Some(editor) = self.form.as_mut().and_then(Form::editor_mut) {
            *editor = Editor::new(format!("{}/", entry.path.display()));
        }
        // Completing a directory keeps it selected; type a prefix or press Down to browse further.
        self.suggestions.entries.clear();
        self.suggestions.query_id += 1;
    }

    fn add_agent_form(&mut self, form: Form) {
        let Form::Agent {
            name,
            provider,
            cwd,
            args,
            orchestrates,
            prompt,
            ..
        } = form
        else {
            return;
        };
        let room = self.room;
        let log_rejection = |field: &str, error: &str| {
            tracing::warn!(
                event = "bus.form.validation_failed",
                room_id = ?room.map(|room| room.0),
                agent = %name.text,
                field,
                path = cwd.text.as_str(),
                %error,
            );
        };
        let mut missing = Vec::new();
        for (field, label, is_missing) in [
            ("name", "Name", name.text.trim().is_empty()),
            ("model", "Model", provider.is_none()),
            ("pwd", "PWD", cwd.text.trim().is_empty()),
        ] {
            if is_missing {
                missing.push((field, format!("{label} is required.")));
            }
        }
        if !missing.is_empty() {
            let fields = missing
                .iter()
                .map(|(field, _)| *field)
                .collect::<Vec<_>>()
                .join(",");
            let error = missing
                .into_iter()
                .map(|(_, error)| error)
                .collect::<Vec<_>>()
                .join(" ");
            log_rejection(&fields, &error);
            self.agent_form_error = Some(error);
            return;
        }
        if orchestrates.is_some_and(|choice| choice.0.is_none()) {
            let error =
                "Orchestrates room is required: create a work room without an orchestrator first.";
            log_rejection("orchestrates", error);
            self.agent_form_error = Some(error.into());
            return;
        }
        let system_prompt = prompt.map(|prompt| prompt.editor.text);
        if system_prompt
            .as_ref()
            .is_some_and(|text| text.trim().is_empty())
        {
            let error = "System prompt is required.";
            log_rejection("system_prompt", error);
            self.agent_form_error = Some(error.into());
            return;
        }
        let name = match self.validate_agent_form_name(&name.text) {
            Ok(name) => name,
            Err(error) => {
                log_rejection("name", &error);
                if let Some(Form::Agent { field, .. }) = &mut self.form {
                    *field = 0;
                }
                self.agent_form_error = Some(error);
                return;
            }
        };
        if let Err(error) = crate::agents::providers::launch::canonical_directory(&cwd.text) {
            log_rejection("pwd", &error);
            if let Some(Form::Agent { field, .. }) = &mut self.form {
                *field = 2;
            }
            self.agent_form_error = Some(error);
            return;
        }
        let Some(room) = self.room else {
            return;
        };
        let input = AddAgent {
            room,
            name: name.clone(),
            provider: provider.expect("validated provider"),
            cwd: cwd.text,
            extra_args: args.text,
            consent_project_hooks: false,
        };
        let command = match orchestrates.and_then(|choice| choice.0) {
            Some(room) => BusCommand::AddOrchestrator(
                input,
                OrchestratorSpec {
                    room,
                    system_prompt,
                },
            ),
            None => BusCommand::AddAgent(input),
        };
        self.submit_agent_creation(command, room, name);
    }

    pub(super) fn add(&mut self) {
        let Some(form) = self.form.clone() else {
            return;
        };
        match form {
            Form::Help { .. } | Form::Settings | Form::ErrorOrchestrator { .. } => {}
            Form::FeishuSetting { cli, editor } => {
                let command = if cli {
                    BusCommand::SetFeishuCliPath(
                        (!editor.text.trim().is_empty()).then(|| editor.text.trim().to_owned()),
                    )
                } else {
                    BusCommand::SetFeishuRecipient(editor.text.trim().to_owned())
                };
                self.queue(command, Effect::None);
                self.set_form(Form::Settings);
            }
            Form::Room(editor) => {
                if !self
                    .pending
                    .iter()
                    .any(|p| matches!(p.command, BusCommand::CreateRoom(_)))
                {
                    self.queue(BusCommand::CreateRoom(editor.text), Effect::None);
                }
            }
            form @ Form::Agent { .. } => self.add_agent_form(form),
            Form::Files(editor) => {
                if let Some(room) = self.room {
                    self.attach_paths(room, vec![editor.text]);
                    self.open_room(room);
                }
            }
            Form::Consent {
                command_id,
                mut input,
                orchestrator,
                ..
            } => {
                self.agent_creations.remove(&command_id);
                input.consent_project_hooks = true;
                let (room, name) = (input.room, input.name.clone());
                let command = match orchestrator {
                    Some(spec) => BusCommand::AddOrchestrator(input, spec),
                    None => BusCommand::AddAgent(input),
                };
                self.submit_agent_creation(command, room, name);
            }
        }
    }
}
