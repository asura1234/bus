//! Prompt recall and history-search navigation.
use super::super::{editor::Editor, BusUi, HistorySearch};
use crate::messaging::model::RoomId;
use crossterm::event::{KeyCode, KeyModifiers};

const MAX_RECALL_PROMPTS: usize = 200;

impl BusUi {
    /// Recall entries oldest first. Local drafts (sent or archived with Esc
    /// Esc) and recent persisted prompts merge by time, so an archived edit of a
    /// sent prompt is newer than that prompt and comes back on the first Up.
    pub(in crate::client::rooms) fn history_entries(&self, room: RoomId) -> Vec<String> {
        let state = &self.snapshot.state;
        let mut stamped: Vec<(u64, &str)> = self
            .locals
            .get(&room)
            .into_iter()
            .flat_map(|local| &local.recall)
            .map(|recalled| (recalled.at_ms, recalled.text.as_str()))
            .collect();
        let mut prompts_seen = std::collections::BTreeSet::new();
        for request in state
            .recent_room_requests(room, u64::MAX)
            .filter(|request| super::super::history::visible_request(request))
        {
            if prompts_seen.insert(request.prompt.id) {
                stamped.push((
                    request.prompt.submitted_at_ms,
                    request.prompt.text.as_str(),
                ));
                if prompts_seen.len() >= MAX_RECALL_PROMPTS {
                    break;
                }
            }
        }
        // Only a durable notice can supply the latest non-request recall entry.
        // The obsolete latest-only cache cannot recreate a hidden diagnostic.
        let latest = state
            .room(room)
            .and_then(|room| room.latest_prompt.as_ref())
            .map(|prompt| prompt.id);
        if let Some(latest_id) = latest {
            if let Some(prompt) = state
                .all_notices_including_archive(room)
                .rev()
                .take_while(|prompt| prompt.id >= latest_id)
                .find(|prompt| prompt.id == latest_id)
            {
                stamped.push((prompt.submitted_at_ms, prompt.text.as_str()));
            }
        }
        // Stable, so same-millisecond entries keep local-before-persisted order.
        stamped.sort_by_key(|(at_ms, _)| *at_ms);
        // Each text once, at its newest position: Up walks distinct prompts.
        let mut seen = std::collections::HashSet::new();
        let mut entries: Vec<String> = stamped
            .into_iter()
            .rev()
            .filter(|(_, text)| seen.insert(*text))
            .map(|(_, text)| text.to_owned())
            .collect();
        entries.reverse();
        entries
    }

    pub(super) fn history_or_move(&mut self, code: KeyCode) {
        let Some(room) = self.room else {
            return;
        };
        let Some(local) = self.locals.get(&room) else {
            return;
        };
        if code == KeyCode::Up && local.text.at_first_line() {
            self.history_older(room);
        } else if code == KeyCode::Down && local.text.at_last_line() {
            self.history_newer(room);
        } else if let Some(local) = self.locals.get_mut(&room) {
            local.composer_scroll = None;
            local.text.key(code, KeyModifiers::NONE);
        }
    }

    pub(super) fn history_older(&mut self, room: RoomId) {
        let entries = self.history_entries(room);
        if entries.is_empty() {
            return;
        }
        let Some(local) = self.locals.get_mut(&room) else {
            return;
        };
        let index = match local.history_index {
            None => {
                local.live_draft = Some(local.text.text.clone());
                entries.len() - 1
            }
            Some(0) => 0,
            Some(index) => index - 1,
        };
        local.history_index = Some(index);
        local.text = Editor::new(entries[index].clone());
        self.text_changed(room);
    }

    pub(super) fn history_newer(&mut self, room: RoomId) {
        let entries = self.history_entries(room);
        let Some(local) = self.locals.get_mut(&room) else {
            return;
        };
        match local.history_index {
            None => {}
            Some(index) if index + 1 < entries.len() => {
                local.history_index = Some(index + 1);
                local.text = Editor::new(entries[index + 1].clone());
                self.text_changed(room);
            }
            Some(_) => {
                local.history_index = None;
                let draft = local.live_draft.take().unwrap_or_default();
                local.text = Editor::new(draft);
                self.text_changed(room);
            }
        }
    }

    pub(super) fn cycle_history_search(&mut self) {
        let Some(room) = self.room else {
            return;
        };
        if self.history_entries(room).is_empty() {
            return;
        }
        match &mut self.history_search {
            None => {
                let live_draft = self
                    .locals
                    .get(&room)
                    .map(|local| local.text.text.clone())
                    .unwrap_or_default();
                self.history_search = Some(HistorySearch {
                    query: String::new(),
                    selected: 0,
                    live_draft,
                });
            }
            Some(search) => search.selected = search.selected.saturating_add(1),
        }
        self.apply_search(room);
    }

    pub(in crate::client::rooms) fn filtered_history(
        &self,
        room: RoomId,
        query: &str,
    ) -> Vec<String> {
        let query = query.to_lowercase();
        self.history_entries(room)
            .into_iter()
            .rev()
            .filter(|text| query.is_empty() || text.to_lowercase().contains(&query))
            .collect()
    }

    pub(super) fn apply_search(&mut self, room: RoomId) {
        let Some(search) = &self.history_search else {
            return;
        };
        let matches = self.filtered_history(room, &search.query);
        if matches.is_empty() {
            return;
        }
        let selected = search.selected % matches.len();
        let text = matches[selected].clone();
        if let Some(search) = &mut self.history_search {
            search.selected = selected;
        }
        if let Some(local) = self.locals.get_mut(&room) {
            local.text = Editor::new(text);
            local.history_index = None;
        }
        self.text_changed(room);
    }

    pub(super) fn cancel_search(&mut self) {
        let Some(search) = self.history_search.take() else {
            return;
        };
        let Some(room) = self.room else {
            return;
        };
        if let Some(local) = self.locals.get_mut(&room) {
            local.text = Editor::new(search.live_draft);
            local.history_index = None;
            local.live_draft = None;
        }
        self.text_changed(room);
    }

    pub(super) fn search_key(&mut self, code: KeyCode, modifiers: KeyModifiers) {
        let Some(room) = self.room else {
            return;
        };
        match (code, modifiers) {
            (KeyCode::Esc, _) => self.cancel_search(),
            (KeyCode::Enter, _) => self.history_search = None,
            (KeyCode::Char('t' | 'T'), KeyModifiers::CONTROL) => {
                if let Some(search) = &mut self.history_search {
                    search.selected = search.selected.saturating_add(1);
                }
                self.apply_search(room);
            }
            (KeyCode::Backspace, _) => {
                if let Some(search) = &mut self.history_search {
                    search.query.pop();
                    search.selected = 0;
                }
                self.apply_search(room);
            }
            (KeyCode::Char(c), modifiers)
                if !modifiers.intersects(
                    KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                ) =>
            {
                if let Some(search) = &mut self.history_search {
                    search.query.push(c);
                    search.selected = 0;
                }
                self.apply_search(room);
            }
            _ => {}
        }
    }
}
