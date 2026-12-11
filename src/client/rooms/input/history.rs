//! Prompt recall and history-search navigation.
use super::super::{editor::Editor, BusUi};
use crate::messaging::model::{PromptId, RequestId, RoomId};
use crossterm::event::{KeyCode, KeyModifiers};

const MAX_RECALL_PROMPTS: usize = 200;

pub(in crate::client::rooms) type SearchCacheKey = (
    RoomId,
    (
        usize,
        Option<RequestId>,
        usize,
        Option<PromptId>,
        Option<PromptId>,
        Option<PromptId>,
    ),
    usize,
    String,
);

#[derive(Clone, Debug)]
pub(in crate::client::rooms) struct HistorySearch {
    pub query: String,
    pub selected: usize,
    pub live_draft: String,
    /// Cached match list keyed by `(room, room_prompt_cache_version, recall_len, query)`
    /// so repaints and draft-only snapshot bumps never rescan room history.
    pub cache_key: Option<SearchCacheKey>,
    pub matches: Vec<String>,
}

impl BusUi {
    /// Recall entries oldest first. Local drafts (sent or archived with Esc
    /// Esc) and recent persisted prompts merge by time, so an archived edit of a
    /// sent prompt is newer than that prompt and comes back on the first Up.
    pub(in crate::client::rooms) fn history_entries(&self, room: RoomId) -> Vec<String> {
        self.room_prompt_entries(room, Some(MAX_RECALL_PROMPTS))
    }

    fn room_prompt_entries(&self, room: RoomId, limit: Option<usize>) -> Vec<String> {
        let state = &self.snapshot.state;
        let mut stamped: Vec<(u64, &str)> = self
            .locals
            .get(&room)
            .into_iter()
            .flat_map(|local| &local.recall)
            .map(|recalled| (recalled.at_ms, recalled.text.as_str()))
            .collect();
        for prompt in state.recent_visible_room_prompts(room, limit) {
            stamped.push((prompt.submitted_at_ms, prompt.text.as_str()));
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
                    cache_key: None,
                    matches: Vec::new(),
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
        self.room_prompt_entries(room, None)
            .into_iter()
            .rev()
            .filter(|text| query.is_empty() || text.to_lowercase().contains(&query))
            .collect()
    }

    pub(super) fn search_cache_key(&self, room: RoomId, query: &str) -> SearchCacheKey {
        let recall_len = self.locals.get(&room).map_or(0, |local| local.recall.len());
        (
            room,
            self.snapshot.state.room_prompt_cache_version(room),
            recall_len,
            query.to_owned(),
        )
    }

    pub(in crate::client::rooms) fn refresh_history_search_cache(&mut self, room: RoomId) {
        let Some((query, cached)) = self
            .history_search
            .as_ref()
            .map(|search| (search.query.clone(), search.cache_key.clone()))
        else {
            return;
        };
        let key = self.search_cache_key(room, &query);
        if cached.as_ref() == Some(&key) {
            return;
        }
        let matches = self.filtered_history(room, &query);
        if let Some(search) = &mut self.history_search {
            search.matches = matches;
            search.cache_key = Some(key);
        }
    }

    pub(super) fn apply_search(&mut self, room: RoomId) {
        self.refresh_history_search_cache(room);
        let Some(search) = &mut self.history_search else {
            return;
        };
        if search.matches.is_empty() {
            return;
        }
        let selected = search.selected % search.matches.len();
        let text = search.matches[selected].clone();
        search.selected = selected;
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
