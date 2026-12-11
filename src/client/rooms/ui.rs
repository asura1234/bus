pub(super) use super::drafts::{
    ComposerSize, LocalRoom, LocalSendStatus, LocalSubmission, Recalled,
};
#[cfg(test)]
use super::editor::Editor;
use super::notices::{command_agent, command_room};
use super::{
    agent_creation::{AgentCreation, DismissedAgentCreation},
    forms::{Form, Rename, Suggestions},
    render::View,
};
#[cfg(test)]
use crate::messaging::model::{BusState, Provider};
use crate::messaging::{
    coordinator::{BusCommand, BusEvent, BusHandle, BusSnapshot},
    model::{AgentId, RequestId, RoomId, RoomKind, RuntimeStatus},
};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::Arc,
};

#[cfg(test)]
#[path = "tests/focus_test.rs"]
mod focus_tests;

#[path = "ui/settings_fields.rs"]
mod settings_fields;

/// Which screen the Bus view shows. A change repaints every terminal cell, so
/// cells a terminal shows differently from the last frame (which the diff
/// encoder would never revisit, like the blank right margin) heal on every
/// screen switch, even in terminals that send no focus events.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct ViewKey {
    pub room: Option<RoomId>,
    pub terminal: Option<AgentId>,
    pub form: Option<std::mem::Discriminant<super::forms::Form>>,
    pub deletion: bool,
}

#[derive(Clone, Debug)]
pub(super) enum Effect {
    None,
    Text(RoomId, u64),
    Recipients(RoomId, u64),
    Files(RoomId),
    Submit,
    Shutdown,
}

#[derive(Clone, Debug)]
pub(super) struct CreationOrigin {
    pub id: u64,
    pub form_generation: Option<u64>,
}

#[derive(Clone, Debug)]
pub(super) struct Pending {
    pub id: u64,
    pub command: BusCommand,
    pub effect: Effect,
    pub enqueued: bool,
    pub result: Option<Result<(), String>>,
}

pub(in crate::client) struct BusUi {
    pub handle: Option<BusHandle>,
    /// Identity read after the attached server's validated welcome.
    pub(super) server_build_sha: Option<String>,
    pub snapshot: Arc<BusSnapshot>,
    pub room: Option<RoomId>,
    pub(super) clipboard_image_reader: fn(usize) -> Option<crate::platform::ClipboardImage>,
    pub(super) locals: BTreeMap<RoomId, LocalRoom>,
    pub(super) pending: VecDeque<Pending>,
    pub(super) creation_origins: VecDeque<CreationOrigin>,
    pub next_id: u64,
    pub error: Option<String>,
    /// Agent errors last written to the client log, so each is logged once.
    pub(super) observed_agent_notices: BTreeMap<AgentId, super::notices::AgentNotices>,
    pub(super) observed_snapshot_error: Option<String>,
    pub(super) observed_request_notices: BTreeMap<RequestId, super::notices::RequestNotices>,
    pub(super) failed: Vec<Pending>,
    pub(super) submissions: Vec<LocalSubmission>,
    // Storage recovered after these commands were rejected but before they
    // settled; settling retries them instead of keeping them failed.
    recovered_storage_failures: BTreeSet<u64>,
    pub(super) terminal: Option<AgentId>,
    pub(super) target_pane: Option<String>,
    pub(super) native_focus_pending: bool,
    pub(super) terminal_navigation: u64,
    pub(super) form: Option<Form>,
    pub(super) agent_form_error: Option<String>,
    pub(super) agent_creations: BTreeMap<u64, AgentCreation>,
    /// Dismissed in-flight launch command IDs awaiting late correlation and
    /// automatic deletion, retired once their server work settles.
    pub(super) dismissed_agent_creations: BTreeMap<u64, DismissedAgentCreation>,
    pub(super) form_generation: u64,
    pub(super) deletion: Option<super::deletion::DeleteDialog>,
    pub(super) rename: Option<Rename>,
    pub(super) recipient_menu: bool,
    pub(super) delivery_menu: Option<crate::messaging::model::SendMode>,
    pub(super) recipient_index: Option<usize>,
    pub(super) suggestions: Suggestions,
    pub(super) view: View,
    pub(super) status_animation_phase: u8,
    pub(super) status_animation_last_tick: Option<std::time::Instant>,
    pub(super) main_scroll: usize,
    pub(super) history_follow_tail: bool,
    pub(super) history: super::history::History,
    pub(super) thumbnails: super::thumbnails::Thumbnails,
    pub(super) link_paths: super::links::PathProbe,
    /// The screen the last view showed: room, agent terminal, form, dialog.
    pub(super) view_key: Option<ViewKey>,
    /// The view switched screens since the client last repainted every cell.
    pub(super) full_repaint: bool,
    /// The client presents Kitty graphics and the host terminal draws them.
    /// The host's image protocol, or None when thumbnails are not drawn.
    pub(super) graphics: Option<super::thumbnails::Protocol>,
    /// Thumbnail bytes were composed but the client has not written them yet.
    pub(super) graphics_unconfirmed: bool,
    /// Region receiving the current left-button drag, if it started a selection.
    pub(super) drag: Option<super::selection::Region>,
    /// History selection as (anchor, head); editor selections live in `Editor`.
    pub(super) history_selection: Option<(super::selection::Point, super::selection::Point)>,
    /// The cell and history link the left button went down on, until it moves.
    pub(super) pressed_link: Option<((u16, u16), super::links::Target)>,
    pub(super) recipient_scroll: u16,
    pub(super) sidebar_scroll: usize,
    pub(super) file_scroll: usize,
    pub(super) last_click: Option<(super::render::Action, std::time::Instant)>,
    pub(super) detail_path: Option<String>,
    /// The cell the pointer last moved to, where `detail_path` was read.
    pub(super) detail_at: (u16, u16),
    pub(super) seed_first_room: bool,
    pub(super) quitting: Option<std::time::Instant>,
    pub(super) force_exit_until: Option<std::time::Instant>,
    /// The daemon runs with `--yolo`, as its connect capabilities report.
    pub(super) yolo: bool,
    pub exit_ready: bool,
    pub(super) history_search: Option<HistorySearch>,
    /// The open Ctrl+F search over the room's chat history.
    pub(super) chat_search: Option<super::chat_search::ChatSearch>,
    pub(super) pending_line_continue: bool,
    pub(super) last_esc: Option<std::time::Instant>,
    pub(super) settings: crate::messaging::prefs::settings::BusSettings,
    pub(super) feishu_status: crate::messaging::coordinator::attention::Status,
    /// None keeps toggles in memory only.
    pub(super) settings_path: Option<std::path::PathBuf>,
    /// Settings focus: color blind mode, sound rows, the compaction limit,
    /// then the sidebar width.
    pub(super) settings_field: usize,
    pub(super) settings_scroll: usize,
    /// Dev builds show a Developer group in Settings (the performance overlay).
    pub(super) dev_settings: bool,
    pub(super) dashboard_pending: Option<std::path::PathBuf>,
    pub(super) dashboard_root: Option<std::path::PathBuf>,
    /// Set only by the coordinator-owning client; `None` never plays a sound.
    pub(super) sound_config: Option<crate::utils::config::SoundConfig>,
    /// System sound names, read from the OS when Settings first opens.
    pub(super) system_sounds: Option<Vec<String>>,
    pub(super) ringer: super::ring::Ringer,
    pub(super) outer_focused: Option<bool>,
}

pub(super) type SearchCacheKey = (
    RoomId,
    (
        usize,
        Option<RequestId>,
        usize,
        Option<crate::messaging::model::PromptId>,
        Option<crate::messaging::model::PromptId>,
        Option<crate::messaging::model::PromptId>,
    ),
    usize,
    String,
);

#[derive(Clone, Debug)]
pub(super) struct HistorySearch {
    pub query: String,
    pub selected: usize,
    pub live_draft: String,
    /// Cached match list keyed by `(room, room_prompt_cache_version, recall_len, query)`
    /// so repaints and draft-only snapshot bumps never rescan room history.
    pub cache_key: Option<SearchCacheKey>,
    pub matches: Vec<String>,
}

impl BusUi {
    pub fn new(snapshot: Arc<BusSnapshot>) -> Self {
        Self::with_clipboard_reader(snapshot, crate::platform::read_clipboard_image)
    }

    pub(super) fn with_clipboard_reader(
        snapshot: Arc<BusSnapshot>,
        clipboard_image_reader: fn(usize) -> Option<crate::platform::ClipboardImage>,
    ) -> Self {
        // Land in the first work room; MASTER is the fallback, not the default.
        let room = snapshot
            .state
            .rooms()
            .find(|r| r.kind == RoomKind::Work)
            .or_else(|| snapshot.state.rooms().next())
            .map(|r| r.id);
        let locals = snapshot
            .state
            .rooms()
            .map(|r| (r.id, LocalRoom::from(r)))
            .collect();
        let seed_first_room = snapshot.state.is_pristine();
        // Existing outcomes were observed before this client attached. Only a new
        // request or a changed cause should create another diagnostic event.
        let observed_request_notices = super::notices::RequestNotices::seed(&snapshot.state);
        let mut ui = Self {
            handle: None,
            server_build_sha: None,
            clipboard_image_reader,
            snapshot,
            room,
            locals,
            pending: VecDeque::new(),
            creation_origins: VecDeque::new(),
            next_id: 1,
            recovered_storage_failures: BTreeSet::new(),
            error: None,
            observed_agent_notices: BTreeMap::new(),
            observed_snapshot_error: None,
            observed_request_notices,
            failed: Vec::new(),
            submissions: Vec::new(),
            terminal: None,
            target_pane: None,
            native_focus_pending: false,
            terminal_navigation: 0,
            form: None,
            agent_form_error: None,
            agent_creations: BTreeMap::new(),
            dismissed_agent_creations: BTreeMap::new(),
            form_generation: 0,
            deletion: None,
            rename: None,
            recipient_menu: false,
            delivery_menu: None,
            recipient_index: Some(0),
            suggestions: Suggestions::default(),
            view: View::default(),
            status_animation_phase: 0,
            status_animation_last_tick: None,
            main_scroll: 0,
            history_follow_tail: true,
            history: super::history::History::default(),
            thumbnails: super::thumbnails::Thumbnails::default(),
            link_paths: super::links::PathProbe::default(),
            view_key: None,
            full_repaint: false,
            graphics: None,
            graphics_unconfirmed: false,
            drag: None,
            history_selection: None,
            pressed_link: None,
            recipient_scroll: 0,
            sidebar_scroll: 0,
            file_scroll: 0,
            last_click: None,
            detail_path: None,
            detail_at: (0, 0),
            seed_first_room,
            quitting: None,
            force_exit_until: None,
            yolo: false,
            exit_ready: false,
            history_search: None,
            chat_search: None,
            pending_line_continue: false,
            last_esc: None,
            settings: crate::messaging::prefs::settings::BusSettings::default(),
            feishu_status: Default::default(),
            settings_path: None,
            settings_field: 0,
            settings_scroll: 0,
            dev_settings: false,
            dashboard_pending: None,
            dashboard_root: crate::utils::env::bus_data_dir(),
            sound_config: None,
            system_sounds: None,
            ringer: super::ring::Ringer::new(std::time::Instant::now()),
            outer_focused: None,
        };
        ui.sync_snapshot_error();
        ui
    }
    /// Applies immediately; a failed save keeps the choice for this run only.
    pub(super) fn toggle_color_blind_mode(&mut self) {
        let on = !self.settings.color_blind_mode;
        self.settings.color_blind_mode = on;
        if let Some(path) = &self.settings_path {
            // Change only this field; the coordinator saves the sound fields.
            match crate::messaging::prefs::settings::update(path, |settings| {
                settings.color_blind_mode = on
            }) {
                Ok(saved) => self.receive_settings(saved),
                Err(error) => tracing::warn!(
                    event = "bus.settings.save_failed",
                    path = %path.display(),
                    field = "color_blind_mode",
                    %error,
                ),
            }
        }
    }
    /// Client-local and not saved: each run starts with the overlay off.
    pub(super) fn toggle_perf_overlay(&mut self) {
        let overlay = &crate::client::perf::OVERLAY;
        overlay.set_on(
            !overlay.is_on(),
            std::time::Instant::now(),
            Some(&self.snapshot.state),
        );
        if let Some(field) = self.perf_overlay_field() {
            self.settings_field = field;
        }
    }

    /// The saved sidebar width; the shell's layout clamps it to the terminal.
    pub(in crate::client) fn sidebar_width(&self) -> u16 {
        self.settings.sidebar_width
    }

    /// The overlay row's Settings focus index, after notification settings.
    pub(super) fn error_orchestrator_field(&self) -> Option<usize> {
        self.dev_settings.then(|| self.feishu_field() + 3)
    }

    pub(super) fn perf_overlay_field(&self) -> Option<usize> {
        self.dev_settings.then(|| self.feishu_field() + 5)
    }
    pub(super) fn dashboard_field(&self) -> Option<usize> {
        self.dev_settings.then(|| self.feishu_field() + 4)
    }

    pub(super) fn developer_sound_field(&self) -> usize {
        1
    }

    /// Room sound fields follow the developer sound checkbox.
    pub(super) fn room_sound_field(&self, index: usize) -> usize {
        self.developer_sound_field() + 1 + index
    }

    pub(super) fn feishu_field(&self) -> usize {
        self.sidebar_width_field() + 1
    }

    pub(super) fn toggle_feishu_notifications(&mut self) {
        self.settings_field = self.feishu_field();
        let on = !self.settings.feishu_notifications;
        // Shown at once; the coordinator's saved copy follows.
        self.settings.feishu_notifications = on;
        self.queue(BusCommand::SetFeishuNotifications(on), Effect::None);
    }

    pub(super) fn queue(&mut self, command: BusCommand, effect: Effect) -> u64 {
        self.pending.retain(|p|p.enqueued || !matches!((&p.effect,&effect),
            (Effect::Text(a,_),Effect::Text(b,_)) | (Effect::Recipients(a,_),Effect::Recipients(b,_)) if a==b));
        let id = self.next_id;
        self.next_id += 1;
        if let Some(room) = command.submission_room() {
            tracing::info!(
                event = "bus.message.submit",
                room_id = room.0,
                command_id = id,
                "Room submit queued for coordinator"
            );
        }
        if matches!(
            &command,
            BusCommand::CreateRoom(_) | BusCommand::AddAgent(_) | BusCommand::AddOrchestrator(..)
        ) {
            self.creation_origins.push_back(CreationOrigin {
                id,
                form_generation: self.form.is_some().then_some(self.form_generation),
            });
        }
        self.pending.push_back(Pending {
            id,
            command,
            effect,
            enqueued: false,
            result: None,
        });
        id
    }
    fn take_creation_origin(&mut self, command_id: u64) -> Option<Option<u64>> {
        let index = self
            .creation_origins
            .iter()
            .position(|origin| origin.id == command_id)?;
        Some(self.creation_origins.remove(index)?.form_generation)
    }
    fn completion_owns_current_form(&mut self, command_id: u64) -> bool {
        let form_generation = self.take_creation_origin(command_id);
        if self.rename.is_some() {
            return false;
        }
        // Esc and selecting a room clear the form and advance generation
        // before a held acknowledgement is applied. A closed form is not
        // enough to navigate: the stored generation may already be stale.
        if let Some(Some(generation)) = form_generation {
            if generation != self.form_generation {
                return false;
            }
        }
        if self.form.is_none() {
            return true;
        }
        form_generation.is_some_and(|generation| generation == Some(self.form_generation))
    }
    pub fn receive_event(&mut self, event: BusEvent) {
        #[cfg(feature = "dev-tools")]
        let Some(event) = crate::messaging::coordinator::ui_hits::hold_ack(event) else {
            return;
        };
        match event {
            BusEvent::DevQuitRequested => self.request_quit(),
            BusEvent::SettingsChanged(settings) => self.receive_settings(settings),
            BusEvent::FeishuStatusChanged(status) => self.receive_feishu_status(status),
            BusEvent::StorageRecovered => self.receive_storage_recovered(),
            BusEvent::DevFocusRequested {
                room,
                agent,
                form_generation,
            } => self.receive_dev_focus(room, agent, form_generation),
            BusEvent::CommandFinished { command_id, result } => {
                // A failed create never emits its own RoomCreated. Drop the origin
                // now so a later acknowledgement cannot adopt the form left open.
                if result.is_err() {
                    self.creation_origins
                        .retain(|origin| origin.id != command_id);
                }
                if let Some(pending) = self.pending.iter_mut().find(|p| p.id == command_id) {
                    if pending.command.submission_room().is_some() {
                        let enter_to_ack_ms = self
                            .submissions
                            .iter()
                            .find(|submission| submission.command_id == command_id)
                            .map(|submission| submission.requested_at.elapsed().as_millis() as u64);
                        tracing::info!(
                            event = "bus.message.ack",
                            command_id,
                            outcome = if result.is_ok() { "queued" } else { "rejected" },
                            enter_to_ack_ms,
                            "Room received submit acknowledgement"
                        );
                    }
                    pending.result = Some(result);
                }
            }
            BusEvent::RoomCreated { room, command_id } => {
                if self.completion_owns_current_form(command_id) {
                    self.open_room(room);
                }
            }
            BusEvent::AgentAdded { agent, command_id } => {
                if !self.receive_agent_added(command_id, agent)
                    && self.completion_owns_current_form(command_id)
                {
                    self.open_terminal(agent);
                }
            }
            BusEvent::AgentLaunchFailed { agent, command_id } => {
                self.receive_agent_launch_failed(command_id, agent);
            }
            BusEvent::TerminalFocused { agent, pane_id }
                if self.terminal == Some(agent)
                    && self
                        .target_pane
                        .as_deref()
                        .is_none_or(|target| target == pane_id) =>
            {
                self.target_pane = Some(pane_id);
            }
            BusEvent::TerminalFocused { .. } => {
                // A newly launched agent's worker request can finish after a later
                // client-side selection. Restore that selection instead of allowing
                // the old native focus to strand its terminal behind the preview.
                // An open rename keeps that terminal shown, and nothing restores
                // focus when the rename closes, so restore it now.
                self.native_focus_pending = self.shown_terminal_pane().is_some();
            }
            BusEvent::Suggestions { query_id, result } if query_id == self.suggestions.query_id => {
                match result {
                    Ok(entries) => {
                        self.suggestions.entries = entries;
                        self.suggestions.selected = 0;
                    }
                    Err(error) => {
                        let path = self
                            .form
                            .as_ref()
                            .and_then(Form::path_query)
                            .map(|(input, _)| input);
                        tracing::warn!(
                            event = "bus.suggestions.failed",
                            query_id,
                            room_id = ?self.room.map(|room| room.0),
                            path = path.as_deref().unwrap_or(""),
                            %error,
                        );
                    }
                }
            }
            BusEvent::SetupRequired {
                command_id,
                input,
                orchestrator,
                notice,
            } => {
                self.take_creation_origin(command_id);
                self.receive_agent_setup(command_id, input, orchestrator, notice);
            }
            _ => {}
        }
    }
    fn receive_storage_recovered(&mut self) {
        let failed = std::mem::take(&mut self.failed);
        for pending in failed {
            if storage_paused(&pending) {
                self.retry_storage_failure(pending);
            } else {
                self.failed.push(pending);
            }
        }
        // The worker can report a rejection and recover in the same loop,
        // before its snapshot lets that rejection settle.
        let unsettled = self
            .pending
            .iter()
            .filter(|pending| storage_paused(pending))
            .map(|pending| pending.id);
        self.recovered_storage_failures.extend(unsettled);
        if let Some(agent) = self
            .terminal
            .filter(|agent| self.snapshot.state.agent(*agent).is_some())
        {
            self.queue(BusCommand::FocusTerminal(agent), Effect::None);
        }
    }

    fn retry_storage_failure(&mut self, pending: Pending) {
        match pending.effect {
            Effect::Text(room, _) => self.queue_draft_text_now(room),
            Effect::Recipients(room, _) => self.recipients_changed(room),
            effect => {
                self.queue(pending.command, effect);
            }
        }
    }

    pub fn receive_snapshot(&mut self, snapshot: Arc<BusSnapshot>) {
        crate::messaging::diagnostics::replies(
            &self.snapshot.state,
            &snapshot.state,
            "bus.reply.received",
        );
        for room in snapshot.state.rooms() {
            self.locals
                .entry(room.id)
                .or_insert_with(|| LocalRoom::from(room));
        }
        let previous = std::mem::replace(&mut self.snapshot, snapshot);
        let filters_changed = self.room.is_some_and(|room| {
            previous.state.room(room).map(|room| room.history_filters)
                != self
                    .snapshot
                    .state
                    .room(room)
                    .map(|room| room.history_filters)
        });
        if filters_changed {
            if let Some(search) = &mut self.chat_search {
                search.jump_to_newest = true;
            }
        }
        self.sync_snapshot_error();
        if let Some(config) = &self.sound_config {
            let alerts = crate::messaging::model::new_developer_notifications(
                &previous.state,
                &self.snapshot.state,
                false,
            );
            // One sound per snapshot: a burst of posts is one interruption, not several.
            if self.settings.developer_sound_enabled && !alerts.is_empty() {
                crate::platform::sound::play_developer(self.settings.developer_sound.as_deref());
            }
            if let Some(room) = super::ring::ringing_room(&previous.state, &self.snapshot.state)
                .filter(|_| alerts.is_empty() && self.ringer.allow(std::time::Instant::now()))
            {
                let name = self
                    .snapshot
                    .state
                    .room(room)
                    .and_then(|room| room.sound_name.as_deref());
                crate::platform::sound::play_named(name, config);
            }
        }
        self.reconcile_deleted_targets(&previous.state);
        self.sync_agent_notices();
        self.sync_request_notices(&previous.state);
    }

    pub fn settle(&mut self) {
        self.sync_snapshot_error();
        while self
            .pending
            .front()
            .is_some_and(|p| p.result.is_some() && self.snapshot.last_command_id >= p.id)
        {
            let Some(pending) = self.pending.pop_front() else {
                break;
            };
            if let Some(result) = &pending.result {
                self.settle_agent_creation(pending.id, result);
            }
            match pending.result.as_ref() {
                Some(Err(error)) => {
                    self.settle_deletion(pending.id);
                    let recovered = self.recovered_storage_failures.remove(&pending.id);
                    let keep =
                        matches!(
                            pending.effect,
                            Effect::Text(..) | Effect::Recipients(..) | Effect::Files(..)
                        ) && super::deletion::target_exists(&pending.command, &self.snapshot.state);
                    self.record_command_failure(&pending, error, recovered, keep);
                    self.restore_failed_submission(pending.id);
                    self.reconcile_failed_alert_settings_command(&pending.command);
                    if keep {
                        if recovered {
                            self.retry_storage_failure(pending);
                        } else {
                            self.failed.push(pending);
                        }
                    }
                }
                Some(Ok(())) => {
                    self.settle_deletion(pending.id);
                    match pending.effect {
                        Effect::Text(room, generation) => {
                            if let Some(local) = self.locals.get_mut(&room) {
                                local.saved_text_generation = generation;
                            }
                        }
                        Effect::Recipients(room, generation) => {
                            if let Some(local) = self.locals.get_mut(&room) {
                                local.saved_recipient_generation = generation;
                            }
                        }
                        Effect::Shutdown => {
                            tracing::info!(
                                event = "bus.quit.saved",
                                command_id = pending.id,
                                last_command_id = self.snapshot.last_command_id,
                                elapsed_ms = ?self.quitting.map(|started| started.elapsed().as_millis() as u64),
                                "Quit shutdown acknowledged after pending commands settled"
                            );
                            self.exit_ready = true;
                        }
                        _ => {}
                    }
                    self.submissions
                        .retain(|submission| submission.command_id != pending.id);
                    // Local editors remain authoritative; an old successful save never replaces
                    // a later generation. Only their exact command is retired here.
                }
                None => {}
            }
        }
        if !self.recovered_storage_failures.is_empty() {
            let pending = &self.pending;
            self.recovered_storage_failures
                .retain(|id| pending.iter().any(|pending| pending.id == *id));
        }
        if self.pending.is_empty()
            && self.quitting.is_some()
            && self.failed.is_empty()
            && !self.exit_ready
        {
            self.queue(BusCommand::Shutdown, Effect::Shutdown);
        }
    }

    /// How soon the client loop should tick again. A command waiting on the
    /// coordinator (a draft save, a send) settles only on a tick, so a 100 ms
    /// cadence would add up to that much to every step of Enter's round trip.
    pub fn tick_interval(&self) -> std::time::Duration {
        if self.pending.is_empty() {
            std::time::Duration::from_millis(100)
        } else {
            std::time::Duration::from_millis(10)
        }
    }

    /// Called only from client update handling. IO lives in the coordinator worker.
    pub fn tick(&mut self) -> bool {
        let now = std::time::Instant::now();
        let mut changed = self.flush_due_drafts(now);
        #[cfg(feature = "dev-tools")]
        for event in crate::messaging::coordinator::ui_hits::released_acks() {
            self.receive_event(event);
            changed = true;
        }
        for _ in 0..256 {
            let Some(event) = self.handle.as_ref().and_then(BusHandle::try_event) else {
                break;
            };
            self.receive_event(event);
            changed = true;
        }
        if let Some(snapshot) = self.handle.as_ref().and_then(BusHandle::snapshot) {
            if snapshot.revision != self.snapshot.revision
                || snapshot.last_command_id != self.snapshot.last_command_id
                || snapshot.error != self.snapshot.error
            {
                self.receive_snapshot(snapshot);
                changed = true;
            }
        }
        self.settle();
        changed |= self.tick_quit(now);
        // Confirmation must reach the worker even while an earlier Submit is
        // awaiting its post-poll snapshot. Preserve command order and exact
        // acknowledgements, but enqueue the prefix through deletion together.
        let dispatch_count = self
            .deletion
            .as_ref()
            .and_then(|dialog| dialog.command_id)
            .and_then(|id| self.pending.iter().position(|pending| pending.id == id))
            .map_or(1, |index| index + 1);
        for pending in self.pending.iter_mut().take(dispatch_count) {
            if !pending.enqueued {
                if let Some(handle) = &self.handle {
                    match handle.try_send(pending.id, pending.command.clone()) {
                        Ok(()) => {
                            pending.enqueued = true;
                            changed = true;
                        }
                        Err(error) => {
                            if self.error.as_ref() != Some(&error) {
                                tracing::warn!(
                                    event = "bus.command.enqueue_failed",
                                    command_id = pending.id,
                                    command = crate::messaging::perf::command_name(&pending.command),
                                    room_id = ?command_room(&pending.command).map(|room| room.0),
                                    agent_id = ?command_agent(&pending.command).map(|agent| agent.0),
                                    %error,
                                    "Coordinator command channel unavailable; command retained"
                                );
                                self.error = Some(error);
                                changed = true;
                            }
                            break;
                        }
                    }
                }
            }
        }
        changed |= self.tick_status_animation(std::time::Instant::now());
        changed |= self.thumbnails.stale();
        changed |= self.link_paths.poll();
        changed
    }

    fn tick_status_animation(&mut self, now: std::time::Instant) -> bool {
        const FRAME_INTERVAL: std::time::Duration = std::time::Duration::from_millis(100);

        let room_animated = self.snapshot.state.rooms().any(|room| {
            matches!(
                self.snapshot.state.room_status(room.id),
                RuntimeStatus::Working | RuntimeStatus::Blocked
            )
        });
        let animated_status_visible = room_animated
            || self.room.is_some_and(|room| {
                self.snapshot.state.agents().any(|agent| {
                    agent.room_id == room
                        && agent.hook_setup_confirmed
                        && !agent.session_binding_invalidated
                        && !agent.deletion_pending
                        && matches!(
                            agent.shown_status(),
                            RuntimeStatus::Working | RuntimeStatus::Blocked
                        )
                })
            });
        if !animated_status_visible {
            self.status_animation_phase = 0;
            self.status_animation_last_tick = None;
            return false;
        }
        let Some(last_tick) = self.status_animation_last_tick else {
            self.status_animation_last_tick = Some(now);
            return false;
        };
        if now.saturating_duration_since(last_tick) < FRAME_INTERVAL {
            return false;
        }
        self.status_animation_phase = self.status_animation_phase.wrapping_add(1) % 84;
        self.status_animation_last_tick = Some(now);
        true
    }
}

pub(super) fn storage_paused_error(error: &str) -> bool {
    error.starts_with("Storage paused;")
}

pub(super) fn storage_paused(pending: &Pending) -> bool {
    matches!(pending.result.as_ref(), Some(Err(error)) if storage_paused_error(error))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ui() -> (BusUi, RoomId) {
        let mut state = BusState::default();
        let room = state.create_room("bus").unwrap();
        let agent = state
            .create_agent(room, "author", Provider::Codex, "/project".into(), None)
            .unwrap();
        state.set_draft_recipients(room, [agent]).unwrap();
        (
            BusUi::new(Arc::new(BusSnapshot {
                state,
                revision: 0,
                last_command_id: 0,
                error: None,
            })),
            room,
        )
    }
    fn acknowledge(ui: &mut BusUi, id: u64, success: bool) {
        ui.receive_event(BusEvent::CommandFinished {
            command_id: id,
            result: if success {
                Ok(())
            } else {
                Err("disk full".into())
            },
        });
        let mut snapshot = (*ui.snapshot).clone();
        snapshot.last_command_id = id;
        snapshot.revision += 1;
        ui.receive_snapshot(Arc::new(snapshot));
        ui.settle();
    }

    #[test]
    fn quit_timeout_logs_pending_snapshot_ack_without_draft_contents() {
        let (mut ui, room) = ui();
        ui.locals
            .get_mut(&room)
            .unwrap()
            .text
            .insert("PRIVATE_DRAFT");
        ui.text_changed(room);
        ui.flush_all_drafts();
        let pending = ui.pending.front_mut().unwrap();
        pending.enqueued = true;
        pending.result = Some(Ok(()));
        ui.request_quit();
        ui.quitting = Some(std::time::Instant::now() - std::time::Duration::from_secs(6));
        let capture = crate::utils::logging::test_capture::Capture::default();
        capture.run(|| {
            ui.tick();
            ui.tick();
        });
        let logs = capture.text();
        assert_eq!(logs.matches("bus.quit.warning").count(), 1, "{logs}");
        for expected in [
            "reason=\"save_timeout\"",
            "pending_count=1",
            "failed_count=0",
            "pending_command=Some(\"set_draft_text\")",
            "pending_enqueued=true",
            "pending_result=\"ok\"",
            "pending_snapshot_ack=false",
            "last_command_id=0",
        ] {
            assert!(logs.contains(expected), "missing {expected}: {logs}");
        }
        assert!(!logs.contains("PRIVATE_"), "{logs}");
        assert!(!ui.exit_ready);
    }

    #[test]
    fn quit_failed_save_logs_failure_branch_and_cause_without_draft_contents() {
        let (mut ui, room) = ui();
        ui.locals
            .get_mut(&room)
            .unwrap()
            .text
            .insert("PRIVATE_DRAFT");
        ui.text_changed(room);
        ui.request_quit();
        ui.receive_event(BusEvent::CommandFinished {
            command_id: 1,
            result: Err("Storage paused; PRIVATE_ERROR".into()),
        });
        let mut snapshot = (*ui.snapshot).clone();
        snapshot.last_command_id = 1;
        ui.receive_snapshot(Arc::new(snapshot));
        let capture = crate::utils::logging::test_capture::Capture::default();
        capture.run(|| {
            ui.tick();
            ui.tick();
        });
        let logs = capture.text();
        assert_eq!(logs.matches("bus.quit.warning").count(), 1, "{logs}");
        assert_eq!(logs.matches("bus.command.failed").count(), 1, "{logs}");
        for expected in [
            "reason=\"failed_command\"",
            "failed_count=1",
            "failed_command_id=Some(1)",
            "failed_command=Some(\"set_draft_text\")",
            "storage_paused=true",
        ] {
            assert!(logs.contains(expected), "missing {expected}: {logs}");
        }
        assert!(logs.contains("PRIVATE_ERROR"), "{logs}");
        assert!(!logs.contains("PRIVATE_DRAFT"), "{logs}");
        assert!(!ui.exit_ready);
    }

    #[test]
    fn storage_recovery_retries_local_edits_and_refreshes_selected_terminal() {
        let (mut ui, room) = ui();
        let agent = ui.snapshot.state.agents().next().unwrap().id;
        ui.open_terminal(agent);
        ui.pending.clear();
        ui.locals
            .get_mut(&room)
            .unwrap()
            .text
            .insert("retained draft");
        ui.failed.push(Pending {
            id: 1,
            command: BusCommand::SetDraftText(room, "retained draft".into()),
            effect: Effect::Text(room, 1),
            enqueued: true,
            result: Some(Err("Storage paused; retrying".into())),
        });

        ui.receive_event(BusEvent::StorageRecovered);

        assert!(ui.failed.is_empty());
        assert!(ui.pending.iter().any(|pending| {
            matches!(&pending.command, BusCommand::SetDraftText(id, _) if *id == room)
        }));
        assert!(ui.pending.iter().any(|pending| {
            matches!(&pending.command, BusCommand::FocusTerminal(id) if *id == agent)
        }));
    }
    #[test]
    fn delivery_logs_receipt_once_when_reply_snapshot_reaches_room() {
        let (mut ui, room) = ui();
        let agent = ui.snapshot.state.agents().next().unwrap().id;
        let mut snapshot = (*ui.snapshot).clone();
        snapshot
            .state
            .set_draft_text(room, "PRIVATE_PROMPT")
            .unwrap();
        let request = snapshot.state.submit_draft(room, 1).unwrap()[0];
        // Project a completed reply from the coordinator, as the UI receives it.
        let mut value = serde_json::to_value(&snapshot.state).unwrap();
        value["rooms"][room.0.to_string()]["latest_replies"][agent.0.to_string()] = serde_json::json!({"request_id": request.0, "agent_id": agent.0,
                "text": "PRIVATE_REPLY", "received_at_ms": 2});
        snapshot.state = serde_json::from_value(value).unwrap();
        snapshot.revision += 1;
        let capture = crate::utils::logging::test_capture::Capture::default();
        capture.run(|| {
            ui.receive_snapshot(Arc::new(snapshot.clone()));
            ui.receive_snapshot(Arc::new(snapshot));
        });
        let logs = capture.text();
        assert_eq!(logs.matches("bus.reply.received").count(), 1, "{logs}");
        assert!(
            logs.contains(&format!("request_id={}", request.0)),
            "{logs}"
        );
        assert!(!logs.contains("PRIVATE_"), "{logs}");
        assert_eq!(
            ui.snapshot.state.room(room).unwrap().latest_replies[&agent].text,
            "PRIVATE_REPLY"
        );
    }
    #[test]
    fn immediate_enter_queues_exact_draft_before_autosave_ack() {
        let (mut ui, room) = ui();
        ui.locals.get_mut(&room).unwrap().text.insert("latest");
        ui.text_changed(room);
        ui.flush_all_drafts();
        ui.request_send(room);
        assert!(ui.locals[&room].text.text.is_empty());
        assert!(ui.pending.iter().any(|pending| matches!(
            &pending.command,
            BusCommand::Submit(id, draft) if *id == room && draft.text == "latest"
        )));
        ui.receive_event(BusEvent::CommandFinished {
            command_id: 1,
            result: Ok(()),
        });
        ui.settle();
        acknowledge(&mut ui, 1, true);
        assert!(
            matches!(ui.pending.front().map(|p| &p.command), Some(BusCommand::Submit(r, _)) if *r == room)
        );
    }
    #[test]
    fn failed_save_does_not_cancel_exact_send() {
        let (mut ui, room) = ui();
        ui.locals
            .get_mut(&room)
            .unwrap()
            .text
            .insert("newer than saved");
        ui.text_changed(room);
        ui.flush_all_drafts();
        ui.queue(BusCommand::LeaveRoom, Effect::None);
        ui.request_send(room);
        acknowledge(&mut ui, 1, false);
        acknowledge(&mut ui, 2, true);
        assert!(ui
            .pending
            .iter()
            .any(|p| matches!(p.command, BusCommand::Submit(..))));
        assert!(ui.locals[&room].text.text.is_empty());
        assert!(ui.error.is_none());
    }
    #[test]
    fn old_submit_ack_preserves_newer_text_and_another_room_draft() {
        let (mut ui, room) = ui();
        ui.locals.get_mut(&room).unwrap().text.insert("sent prompt");
        ui.text_changed(room);
        ui.flush_all_drafts();
        let saved = ui.pending.front().expect("draft save").id;
        ui.request_send(room);
        let id = ui
            .pending
            .iter()
            .find(|pending| matches!(pending.command, BusCommand::Submit(..)))
            .unwrap()
            .id;
        acknowledge(&mut ui, saved, true);
        ui.locals.get_mut(&room).unwrap().text.insert("next prompt");
        ui.text_changed(room);
        acknowledge(&mut ui, id, true);
        assert_eq!(ui.locals[&room].text.text, "next prompt");
    }
}
