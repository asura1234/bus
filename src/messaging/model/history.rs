//! Settled requests and room notices that no longer change, kept out of
//! `state.json`. The coordinator appends them to `history.jsonl`; in memory they
//! sit behind one `Arc`, so cloning the state for a save or a UI snapshot copies
//! only the live part.
use super::{
    archive_indexes::{AgentHistorySummary, ArchiveIndexes},
    AgentId, Author, PendingFinal, Prompt, PromptId, Request, RequestId, RoomId,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// A settled request or a notice older than this is archived.
pub(crate) const ARCHIVE_AFTER_MS: u64 = 10 * 60 * 1000;
/// Retention for transient routing/dedupe metadata, never message history.
pub(crate) const HISTORY_RETENTION_MS: u64 = 7 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct History {
    pub(super) requests: BTreeMap<RequestId, Arc<Request>>,
    request_rooms: BTreeMap<RoomId, BTreeSet<RequestId>>,
    indexes: ArchiveIndexes,
    pub(super) groups: super::history_index::HistoryIndex,
    /// Derived at insert/load; request bodies remain shared. The archive is
    /// append-only except for an explicit restart `--clear-data`.
    messages: BTreeMap<(PromptId, RequestId), Arc<Request>>,
    pub(super) rooms: BTreeMap<RoomId, String>,
    /// Per room, in id order.
    pub(super) notices: BTreeMap<RoomId, BTreeMap<PromptId, Arc<Prompt>>>,
}

/// One archived item, as it is stored on one line of `history.jsonl`.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub(crate) enum Archived {
    #[serde(rename = "request")]
    Request(Box<Request>),
    #[serde(rename = "room_deleted")]
    Room { id: RoomId, name: String },
    #[serde(rename = "notice")]
    Notice { room: RoomId, prompt: Box<Prompt> },
}

fn settled_at_ms(request: &Request) -> u64 {
    request
        .completed_at_ms
        .unwrap_or(request.prompt.submitted_at_ms)
}

impl History {
    pub(crate) fn len(&self) -> usize {
        self.requests.len()
            + self.notices.values().map(BTreeMap::len).sum::<usize>()
            + self.rooms.len()
    }

    /// Every item, requests first, each in id order.
    pub(crate) fn items(&self) -> impl Iterator<Item = Archived> + '_ {
        self.requests
            .values()
            .map(|request| Archived::Request(Box::new(Request::clone(request))))
            .chain(self.notices.iter().flat_map(|(room, notices)| {
                notices.values().map(|prompt| Archived::Notice {
                    room: *room,
                    prompt: Box::new(Prompt::clone(prompt)),
                })
            }))
            .chain(self.rooms.iter().map(|(id, name)| Archived::Room {
                id: *id,
                name: name.clone(),
            }))
    }

    /// The items of `self` that `older` lacks: what an append must add.
    pub(crate) fn added_since<'a>(
        &'a self,
        older: &'a Self,
    ) -> impl Iterator<Item = Archived> + 'a {
        self.requests
            .iter()
            .filter(|(id, _)| !older.requests.contains_key(id))
            .map(|(_, request)| Archived::Request(Box::new(Request::clone(request))))
            .chain(self.notices.iter().flat_map(move |(room, notices)| {
                notices
                    .iter()
                    .filter(move |(id, _)| {
                        !older
                            .notices
                            .get(room)
                            .is_some_and(|known| known.contains_key(id))
                    })
                    .map(move |(_, prompt)| Archived::Notice {
                        room: *room,
                        prompt: Box::new(Prompt::clone(prompt)),
                    })
            }))
            .chain(
                self.rooms
                    .iter()
                    .filter(|(id, _)| !older.rooms.contains_key(id))
                    .map(|(id, name)| Archived::Room {
                        id: *id,
                        name: name.clone(),
                    }),
            )
    }

    /// Requests newly archived since `older`, in O(delta) via lineage + append
    /// offset so out-of-order lower IDs are never missed and unchanged prefixes
    /// are never rescanned.
    pub(crate) fn newly_archived_requests_since<'a>(&'a self, older: &Self) -> Vec<&'a Request> {
        let old_len = older.indexes.request_order.len();
        if self.indexes.request_order.len() >= old_len
            && (old_len == 0 || self.indexes.same_append_lineage(&older.indexes))
        {
            return self.indexes.request_order[old_len..]
                .iter()
                .filter_map(|id| self.request(*id))
                .collect();
        }
        self.requests
            .iter()
            .filter(|(id, _)| !older.requests.contains_key(id))
            .map(|(_, request)| request.as_ref())
            .collect()
    }

    /// Notices newly archived since `older`, in O(delta) via lineage + append offset.
    pub(crate) fn newly_archived_notices_since<'a>(
        &'a self,
        older: &Self,
    ) -> Vec<(RoomId, &'a Prompt)> {
        let old_len = older.indexes.notice_order.len();
        if self.indexes.notice_order.len() >= old_len
            && (old_len == 0 || self.indexes.same_append_lineage(&older.indexes))
        {
            return self.indexes.notice_order[old_len..]
                .iter()
                .filter_map(|(room, id)| {
                    self.notices
                        .get(room)
                        .and_then(|map| map.get(id))
                        .map(|prompt| (*room, prompt.as_ref()))
                })
                .collect();
        }
        self.notices
            .iter()
            .flat_map(move |(room, notices)| {
                notices
                    .iter()
                    .filter(move |(id, _)| {
                        !older
                            .notices
                            .get(room)
                            .is_some_and(|known| known.contains_key(id))
                    })
                    .map(move |(_, prompt)| (*room, prompt.as_ref()))
            })
            .collect()
    }

    pub(crate) fn contains(&self, item: &Archived) -> bool {
        match item {
            Archived::Room { id, .. } => self.rooms.contains_key(id),
            Archived::Request(request) => self.requests.contains_key(&request.id),
            Archived::Notice { room, prompt } => self
                .notices
                .get(room)
                .is_some_and(|notices| notices.contains_key(&prompt.id)),
        }
    }

    pub(crate) fn insert(&mut self, item: Archived) {
        match item {
            Archived::Room { id, name } => {
                self.rooms.insert(id, name);
            }
            Archived::Request(request) => self.insert_request(Arc::new(*request)),
            Archived::Notice { room, prompt } => self.insert_notice(room, Arc::from(prompt)),
        }
    }

    fn insert_request(&mut self, request: Arc<Request>) {
        let previous = self.requests.insert(request.id, Arc::clone(&request));
        if let Some(prev) = previous.as_ref() {
            self.messages.remove(&(prev.prompt.id, prev.id));
            if let Some(ids) = self.request_rooms.get_mut(&prev.room_id) {
                ids.remove(&prev.id);
            }
        }
        self.request_rooms
            .entry(request.room_id)
            .or_default()
            .insert(request.id);
        self.groups.insert(&request);
        self.messages
            .insert((request.prompt.id, request.id), Arc::clone(&request));
        self.indexes
            .record_request(&request, previous.as_deref(), &self.messages);
    }

    fn insert_notice(&mut self, room: RoomId, prompt: Arc<Prompt>) {
        let prompt_id = prompt.id;
        let replaced = self
            .notices
            .entry(room)
            .or_default()
            .insert(prompt_id, Arc::clone(&prompt))
            .is_some();
        self.indexes.record_notice(room, &prompt, replaced);
    }

    pub(super) fn request(&self, id: RequestId) -> Option<&Request> {
        self.requests.get(&id).map(Arc::as_ref)
    }

    pub(super) fn recent_room_requests(
        &self,
        room: RoomId,
        before: u64,
    ) -> impl Iterator<Item = &Request> {
        self.request_rooms
            .get(&room)
            .into_iter()
            .flat_map(move |ids| ids.range(..RequestId(before)).rev())
            .filter_map(|id| self.request(*id))
    }

    /// Distinct visible archived prompts in `room`, newest first, in O(1) per entry.
    pub(super) fn recent_visible_room_prompts(
        &self,
        room: RoomId,
    ) -> impl Iterator<Item = &Prompt> {
        self.indexes
            .visible_room_prompts
            .get(&room)
            .into_iter()
            .flat_map(|prompts| prompts.values().rev())
            .filter_map(|id| self.request(*id).map(|request| &request.prompt))
    }

    pub(super) fn visible_room_prompt_summary(&self, room: RoomId) -> (usize, Option<PromptId>) {
        self.indexes
            .visible_room_prompts
            .get(&room)
            .map_or((0, None), |prompts| {
                (prompts.len(), prompts.last_key_value().map(|(id, _)| *id))
            })
    }

    pub(super) fn agent_summary(&self, agent: AgentId) -> Option<AgentHistorySummary> {
        self.indexes.agent_summaries.get(&agent).copied()
    }

    pub(super) fn has_idle_alert_roster(&self, room: RoomId, idle: &BTreeSet<AgentId>) -> bool {
        self.indexes
            .idle_alert_rosters
            .get(&room)
            .is_some_and(|rosters| rosters.contains(idle))
    }

    pub(super) fn latest_restart_ms(&self, room: RoomId) -> Option<u64> {
        self.indexes.latest_restart_ms.get(&room).copied()
    }

    pub(super) fn attested_turn_requests(
        &self,
        agent: AgentId,
        launch: &str,
        session: &Option<String>,
        turn: &str,
    ) -> impl Iterator<Item = &Request> {
        let key = (agent, launch.to_owned(), session.clone(), turn.to_owned());
        self.indexes
            .attested_turns
            .get(&key)
            .into_iter()
            .flat_map(|ids| ids.iter().filter_map(|id| self.request(*id)))
    }

    pub(super) fn abandoned_outcomes_in_room(
        &self,
        room: RoomId,
        floor_ms: u64,
    ) -> impl Iterator<Item = &Request> {
        self.indexes
            .abandoned_outcomes
            .range((room, floor_ms, RequestId(0))..=(room, u64::MAX, RequestId(u64::MAX)))
            .filter_map(|((_, _, id), ())| self.request(*id))
    }

    pub(super) fn requests_for_message(&self, message: PromptId) -> impl Iterator<Item = &Request> {
        self.messages
            .range((message, RequestId(0))..=(message, RequestId(u64::MAX)))
            .map(|(_, request)| request.as_ref())
    }

    /// Drops archived requests and the indexes derived from them. Room names
    /// and notices stay; they are not dashboard request history.
    pub(super) fn clear_requests(&mut self) {
        self.requests.clear();
        self.request_rooms.clear();
        self.groups = super::history_index::HistoryIndex::default();
        self.messages.clear();
        self.indexes.clear_requests(&self.notices);
    }

    pub(super) fn room_notices(&self, room: RoomId) -> impl DoubleEndedIterator<Item = &Prompt> {
        self.notices
            .get(&room)
            .into_iter()
            .flat_map(|notices| notices.values().map(Arc::as_ref))
    }
}

/// Retention bound for historical spent-fingerprint metadata.
const DIALOG_ANSWER_TTL_MS: u64 = 60 * 60 * 1000;

impl super::BusState {
    /// Replies to developer messages belong to their original exchange. A
    /// shared final is shown once per room, even across history page boundaries.
    /// Agent-authored answers are delivered to the requester and are not
    /// repeated here; history names that omission instead of dropping the row.
    pub(crate) fn developer_history_reply<'a>(
        &self,
        request: &'a Request,
    ) -> Option<&'a PendingFinal> {
        if request.prompt.author != Author::Developer || !request.visible_in_history() {
            return None;
        }
        let reply = request.completed_reply.as_ref()?;
        if reply.content.text.trim().is_empty() {
            return None;
        }
        if let Some(group) = reply.group {
            let room = request.room_id;
            let source = self
                .requests
                .history_index()
                .first_developer_reply(room, group)
                .into_iter()
                .chain(self.history.groups.first_developer_reply(room, group))
                .min();
            if source != Some(request.id) || self.posted_developer_reply(request, &reply.content) {
                return None;
            }
        }
        Some(&reply.content)
    }

    /// An uncorrelated send can also carry the answer. Suppress a captured
    /// copy only when the same agent posted the same body in this conversation
    /// during the request's turn.
    fn posted_developer_reply(&self, request: &Request, reply: &PendingFinal) -> bool {
        let start = request
            .latency
            .native_requested_at_ms
            .unwrap_or(request.prompt.submitted_at_ms);
        let is_copy = |notice: &Prompt| {
            notice.author == Author::Agent(request.agent_id)
                && (start..=reply.received_at_ms).contains(&notice.submitted_at_ms)
                && notice.text.trim() == reply.text.trim()
        };
        let archived = self
            .history
            .notices
            .get(&request.room_id)
            .into_iter()
            .flat_map(|notices| {
                notices
                    .range(PromptId(request.id.0.saturating_add(1))..)
                    .map(|(_, prompt)| prompt.as_ref())
            });
        let live = self.room(request.room_id).into_iter().flat_map(|room| {
            let first = room
                .notices
                .partition_point(|notice| notice.id.0 <= request.id.0);
            room.notices[first..].iter()
        });
        let before_reply = |notice: &&Prompt| notice.submitted_at_ms <= reply.received_at_ms;
        archived
            .take_while(before_reply)
            .chain(live.take_while(before_reply))
            .any(is_copy)
    }

    /// Resolves a room reply only to the sender of a visible history entry.
    pub(crate) fn history_reply_sender(&self, room: RoomId, source: PromptId) -> Option<AgentId> {
        let notice = self
            .room(room)
            .and_then(|room| {
                let index = room
                    .notices
                    .binary_search_by_key(&source, |notice| notice.id)
                    .ok()?;
                room.notices.get(index)
            })
            .or_else(|| {
                self.history
                    .notices
                    .get(&room)?
                    .get(&source)
                    .map(Arc::as_ref)
            });
        let author = notice.map(|notice| &notice.author).or_else(|| {
            self.requests_for_message(source)
                .find(|request| request.room_id == room && request.visible_in_history())
                .map(|request| &request.prompt.author)
        });
        let sender = match author {
            Some(Author::Agent(sender)) => *sender,
            Some(_) => return None,
            None => {
                let request = self.request(RequestId(source.0))?;
                if request.room_id != room || self.developer_history_reply(request).is_none() {
                    return None;
                }
                request.agent_id
            }
        };
        self.agent(sender)
            .filter(|agent| !agent.deletion_pending)
            .map(|agent| agent.id)
    }

    /// Establish the recovery boundary before any routing/event pass can run.
    pub(crate) fn advance_routing_floor(&mut self, now_ms: u64) {
        self.routing_before_ms = self
            .routing_before_ms
            .max(now_ms.saturating_sub(HISTORY_RETENTION_MS));
    }

    /// Moves settled requests and old notices into permanent history and prunes
    /// only transient routing and dedupe metadata. True when anything changed.
    pub(crate) fn archive(&mut self, now_ms: u64) -> bool {
        let before = self.routing_before_ms;
        self.advance_routing_floor(now_ms);
        let pending = self.retain_unrouted_worker_replies() | self.retain_worker_outcomes(now_ms);
        let moved = self.archive_settled(now_ms.saturating_sub(ARCHIVE_AFTER_MS));
        let spent = self.drop_spent_ids(now_ms);
        let routes = self.reply_routes.len();
        let (event_groups, _) = self.worker_pending_sources();
        let retained: std::collections::BTreeSet<_> = self
            .all_requests_including_archive()
            .filter(|r| {
                self.routing_source(r)
                    || self.reply_delivery_pending(r)
                    || event_groups.contains(&r.group.unwrap_or(r.id))
            })
            .flat_map(|r| [r.id, r.group.unwrap_or(r.id)])
            .collect();
        self.reply_routes.retain(|id, route| {
            retained.contains(id)
                || route
                    .notification()
                    .is_some_and(|notice| retained.contains(&notice))
        });
        let events = self.prune_worker_events(now_ms);
        pending
            | moved
            | spent
            | events
            | (routes != self.reply_routes.len())
            | (before != self.routing_before_ms)
    }

    /// Drops dashboard history before a confirmed restart save. Settled
    /// requests and their replies go, including the `history.jsonl` archive,
    /// and every launch attempt goes with them. A queued or active request
    /// stays, as does a settled request a queue, the agent's current request,
    /// or an open group still needs.
    pub(crate) fn clear_dashboard_data(&mut self) -> bool {
        let cleared_launches = !self.launch_attempts.is_empty();
        if cleared_launches {
            self.launch_attempts = Arc::default();
            for agent in self.agents.values_mut() {
                agent.launch_attempt_id = None;
            }
        }
        let cleared_archive = !self.history.requests.is_empty();
        if cleared_archive {
            Arc::make_mut(&mut self.history).clear_requests();
        }
        let protected_groups: std::collections::BTreeSet<RequestId> = self
            .requests
            .values()
            .filter(|request| !request.settled())
            .map(|request| request.group.unwrap_or(request.id))
            .collect();
        let protected_ids: std::collections::BTreeSet<RequestId> = self
            .queues
            .values()
            .flatten()
            .copied()
            .chain(
                self.agents
                    .values()
                    .filter_map(|agent| agent.current_request),
            )
            .collect();
        let remove: Vec<RequestId> = self
            .requests
            .values()
            .filter(|request| {
                request.settled()
                    && !protected_ids.contains(&request.id)
                    && !protected_groups.contains(&request.group.unwrap_or(request.id))
            })
            .map(|request| request.id)
            .collect();
        let cleared_live = !remove.is_empty();
        for id in remove {
            self.requests.remove(&id);
        }
        let routes = self.reply_routes.len();
        let needed: std::collections::BTreeSet<RequestId> = self
            .requests
            .values()
            .flat_map(|request| [request.id, request.reply_key()])
            .collect();
        self.reply_routes.retain(|id, _| needed.contains(id));
        cleared_launches || cleared_archive || cleared_live || routes != self.reply_routes.len()
    }

    pub(super) fn routing_source(&self, request: &Request) -> bool {
        self.event_backfill_source(request) || self.requests.contains_key(&request.id)
    }

    /// Inline sources may still owe live delivery, but that must not resurrect
    /// expired outcome events during upgrade or before the first archive pass.
    pub(super) fn event_backfill_source(&self, request: &Request) -> bool {
        !request.settled() || settled_at_ms(request) >= self.routing_before_ms
    }

    /// Settled requests no agent, queue or open group refers to, and notices,
    /// once `cutoff` is past them.
    fn archive_settled(&mut self, cutoff: u64) -> bool {
        let referenced: std::collections::BTreeSet<RequestId> = self
            .agents
            .values()
            .filter_map(|agent| agent.current_request)
            .chain(self.queues.values().flatten().copied())
            .collect();
        let open_groups: std::collections::BTreeSet<RequestId> = self
            .requests
            .values()
            .filter(|request| !request.settled())
            .map(|request| request.group.unwrap_or(request.id))
            .chain(
                self.agents
                    .values()
                    .filter_map(|agent| agent.current_request),
            )
            .collect();
        let requests: Vec<RequestId> = self
            .requests
            .values()
            .filter(|request| {
                request.settled()
                    && settled_at_ms(request) <= cutoff
                    && !referenced.contains(&request.id)
                    && !open_groups.contains(&request.group.unwrap_or(request.id))
            })
            .map(|request| request.id)
            .collect();
        let notices: Vec<(RoomId, usize)> = self
            .rooms
            .values()
            .map(|room| {
                let old = room
                    .notices
                    .iter()
                    .take_while(|notice| notice.submitted_at_ms <= cutoff)
                    .count();
                (room.id, old)
            })
            .filter(|(_, old)| *old > 0)
            .collect();
        if requests.is_empty() && notices.is_empty() {
            return false;
        }
        let history = Arc::make_mut(&mut self.history);
        for id in requests {
            if let Some(request) = self.requests.remove(&id) {
                history.insert(Archived::Request(Box::new(request)));
            }
        }
        for (room, old) in notices {
            if let Some(live) = self.rooms.get_mut(&room) {
                for prompt in live.notices.drain(..old) {
                    history.insert(Archived::Notice {
                        room,
                        prompt: Box::new(prompt),
                    });
                }
            }
        }
        true
    }

    /// A deleted room's notices must leave the live room before it is removed.
    pub(super) fn archive_room_notices(&mut self, room: RoomId) {
        if let Some(live) = self.rooms.get_mut(&room) {
            let history = Arc::make_mut(&mut self.history);
            for prompt in live.notices.drain(..) {
                history.insert(Archived::Notice {
                    room,
                    prompt: Box::new(prompt),
                });
            }
        }
    }

    pub(crate) fn notice(&self, id: PromptId) -> Option<&Prompt> {
        self.rooms
            .values()
            .flat_map(|r| &r.notices)
            .find(|p| p.id == id)
            .or_else(|| {
                self.history
                    .notices
                    .values()
                    .find_map(|room| room.get(&id).map(Arc::as_ref))
            })
    }

    pub(crate) fn agent_label(&self, id: AgentId) -> String {
        if let Some(agent) = self.agent(id) {
            return agent.name.clone();
        }
        let name = self
            .retired_agent(id)
            .map(|a| a.name.clone())
            .unwrap_or_else(|| format!("Agent {}", id.0));
        format!("{name} [deleted]")
    }

    pub(crate) fn history_room_name(&self, id: RoomId) -> Option<&str> {
        self.room(id)
            .map(|r| r.name.as_str())
            .or_else(|| self.history.rooms.get(&id).map(String::as_str))
    }

    pub(crate) fn history_rooms(&self) -> impl Iterator<Item = (RoomId, &str)> {
        self.history
            .rooms
            .iter()
            .filter(|(id, _)| self.room(**id).is_none())
            .map(|(id, name)| (*id, name.as_str()))
    }

    /// Spent fingerprints past their lifetime, and callback ids and provider
    /// turns of launches no agent runs any more, can never match again:
    /// callbacks are consumed only from an agent's current launch. Keeping them
    /// would only grow every save.
    fn drop_spent_ids(&mut self, now_ms: u64) -> bool {
        let answers = self.spent_dialog_answers.len();
        self.spent_dialog_answers.retain(|_, observed_at_ms| {
            now_ms.saturating_sub(*observed_at_ms) <= DIALOG_ANSWER_TTL_MS
        });
        let launches: std::collections::BTreeSet<String> = self
            .agents
            .values()
            .filter_map(|agent| agent.runtime_identity.launch_id.clone())
            .collect();
        let callbacks = self.consumed_callbacks.len();
        Arc::make_mut(&mut self.consumed_callbacks).retain(|_, launch| {
            launch
                .as_ref()
                .is_none_or(|launch| launches.contains(launch))
        });
        let live = |key: &String| {
            key.split('\0')
                .next()
                .is_some_and(|launch| launches.contains(launch))
        };
        let retried = self.retried_provider_turns.len();
        self.retried_provider_turns.retain(live);
        let turns = self.consumed_provider_turns.len() + self.unrelated_provider_turns.len();
        let consumed: std::collections::BTreeSet<String> = self
            .consumed_provider_turns
            .iter()
            .filter(|key| live(key))
            .cloned()
            .collect();
        let unrelated: std::collections::BTreeSet<String> = self
            .unrelated_provider_turns
            .iter()
            .filter(|key| live(key))
            .cloned()
            .collect();
        let changed = retried != self.retried_provider_turns.len()
            || answers != self.spent_dialog_answers.len()
            || callbacks != self.consumed_callbacks.len()
            || turns != consumed.len() + unrelated.len();
        self.consumed_provider_turns = consumed;
        self.unrelated_provider_turns = unrelated;
        changed
    }
}
