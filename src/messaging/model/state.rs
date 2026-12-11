//! State operations for the messaging state.
use crate::messaging::prefs::colors;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use {
    super::{
        history::History, AgentId, ModelError, Prompt, PromptId, Request, RequestId, Room, RoomId,
    },
    crate::messaging::model::RoomAgent,
};

/// Ephemeral per-process cache of rooms whose archived worker outcomes have
/// already been reconciled while staffed, plus any temporarily restart-suppressed
/// request IDs awaiting the end of their 15-minute restart grace window.
/// Always compares equal so it never perturbs `BusState` equality (e.g. disk
/// recovery comparing reloaded state against `durable_state`).
#[derive(Clone, Debug, Default)]
pub(super) struct ReconciledArchiveRooms {
    pub(super) rooms: BTreeSet<RoomId>,
    /// Requests temporarily suppressed by a restart grace window: `(request_id, retry_after_ms)`.
    pub(super) restart_deferred: BTreeMap<RequestId, u64>,
}

impl PartialEq for ReconciledArchiveRooms {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for ReconciledArchiveRooms {}

impl ReconciledArchiveRooms {
    pub(super) fn absorb(&mut self, other: &Self) {
        self.rooms = other.rooms.clone();
        self.restart_deferred = other.restart_deferred.clone();
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct BusState {
    pub(super) next_id: u64,
    pub(super) next_status_revision: u64,
    #[serde(default, with = "super::launch_attempts::records")]
    pub(super) launch_attempts: Arc<BTreeMap<u64, super::launch_attempts::LaunchAttempt>>,
    pub(super) rooms: BTreeMap<RoomId, Room>,
    #[serde(deserialize_with = "deserialize_agents")]
    pub(super) agents: BTreeMap<AgentId, RoomAgent>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) bots: BTreeMap<String, super::bots::Bot>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) retired_agents: BTreeMap<AgentId, super::staffing::RetiredAgent>,
    pub(super) requests: super::request_map::RequestMap,
    /// Recovery floor for transient routing metadata; old audit records remain readable.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub(super) routing_before_ms: u64,
    pub(super) queues: BTreeMap<AgentId, Vec<RequestId>>,
    /// Pending, one terminal notification, or seen per answered request.
    /// Kept outside the immutable request archive so acknowledgements
    /// of older replies are durable without rewriting append-only history.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) reply_routes: BTreeMap<RequestId, super::reply_routing::ReplyRoute>,
    /// Older snapshots keyed shared finals only for their orchestrator author.
    #[serde(default)]
    pub(super) reply_routes_by_request: bool,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(super) worker_events: BTreeMap<String, super::worker_events::WorkerEvent>,
    /// Applied provider callbacks and published report finals by identity,
    /// with the launch whose spool they
    /// came from; a re-spooled duplicate is refused while its id is kept.
    /// `None` marks ids carried over from a version 1 file, launch unknown.
    /// Snapshots share retained keys; consuming or pruning a key copies them.
    #[serde(default, with = "callback_keys")]
    pub(super) consumed_callbacks: Arc<BTreeMap<String, Option<String>>>,
    /// Version 1 shapes of the spent-id guards, read once on load and moved
    /// into `consumed_callbacks` and `spent_dialog_answers`; never written.
    #[serde(default, skip_serializing)]
    pub(super) consumed_callback_ids: BTreeSet<String>,
    #[serde(default, skip_serializing)]
    pub(super) consumed_dialog_fingerprints: BTreeSet<String>,
    pub(super) consumed_provider_turns: BTreeSet<String>,
    /// Failed attempts whose delivery has moved to a guarded new turn.
    #[serde(default)]
    pub(super) retried_provider_turns: BTreeSet<String>,
    /// Provider turns the agent started on its own (a task notification, or the
    /// user typing in its terminal). Their later hooks are activity, never a
    /// reply or an error for the request Bus is waiting on.
    #[serde(default)]
    pub(super) unrelated_provider_turns: BTreeSet<String>,
    pub(super) visible_room: Option<RoomId>,
    /// Dialog fingerprints already spent on an answer, by digest, with when
    /// they were observed; each is single-use until it expires.
    #[serde(default)]
    pub(super) spent_dialog_answers: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub(super) attention_episodes: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "super::AttentionDelivery::is_empty")]
    pub(super) attention_delivery: super::AttentionDelivery,
    #[serde(default, skip_serializing_if = "super::feishu::FeishuState::is_empty")]
    pub(crate) feishu: super::feishu::FeishuState,
    /// Settled requests and notices archived in `history.jsonl`, never in
    /// `state.json`; shared so cloning the state does not copy them.
    #[serde(skip)]
    pub(super) history: Arc<History>,
    /// In-memory rooms whose archived worker outcomes have already been
    /// reconciled while staffed with a live orchestrator (cleared on reload so
    /// legacy upgrades backfill once per room).
    #[serde(skip)]
    pub(super) reconciled_archive_rooms: ReconciledArchiveRooms,
}

fn is_zero(value: &u64) -> bool {
    *value == 0
}

fn deserialize_agents<'de, D>(deserializer: D) -> Result<BTreeMap<AgentId, RoomAgent>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let mut agents = BTreeMap::<AgentId, RoomAgent>::deserialize(deserializer)?;
    backfill_colors(
        &mut agents,
        |agent| &mut agent.color,
        colors::is_agent_color,
        |occupied| colors::next_agent_color(occupied.iter().copied()),
    );
    backfill_colors(
        &mut agents,
        |agent| &mut agent.accessible_color,
        colors::is_accessible_agent_color,
        |occupied| colors::next_accessible_agent_color(occupied.iter().copied()),
    );
    Ok(agents)
}

fn backfill_colors(
    agents: &mut BTreeMap<AgentId, RoomAgent>,
    color: fn(&mut RoomAgent) -> &mut [u8; 3],
    valid: fn([u8; 3]) -> bool,
    next: fn(&[[u8; 3]]) -> [u8; 3],
) {
    let mut room_colors = BTreeMap::<RoomId, Vec<[u8; 3]>>::new();
    // Reserve all saved, readable colors before filling missing legacy fields,
    // including those belonging to agents later in ID order.
    for agent in agents.values_mut() {
        if valid(*color(agent)) {
            room_colors
                .entry(agent.room_id)
                .or_default()
                .push(*color(agent));
        }
    }
    for agent in agents.values_mut() {
        if !valid(*color(agent)) {
            let occupied = room_colors.entry(agent.room_id).or_default();
            *color(agent) = next(occupied);
            occupied.push(*color(agent));
        }
    }
}

impl BusState {
    /// A poll can refresh observation clocks and causal revisions in memory
    /// without rewriting the durable state. Any status edge, settlement, or
    /// other model change still needs an atomic save before delivery resumes.
    /// Drops completed replies that are on disk but whose delivery journal
    /// has not committed, so the next save still treats them as new.
    pub(crate) fn hide_completed_replies(&mut self, ids: &BTreeSet<RequestId>) {
        for id in ids {
            if let Some(request) = self.requests.get_mut(id) {
                request.completed_reply = None;
            }
        }
    }

    pub(crate) fn durable_poll_change_from(&self, previous: &Self) -> bool {
        if self.next_id != previous.next_id
            || self.launch_attempts != previous.launch_attempts
            || self.retired_agents != previous.retired_agents
            || self.bots != previous.bots
            || self.rooms != previous.rooms
            || self.routing_before_ms != previous.routing_before_ms
            || self.requests != previous.requests
            || self.queues != previous.queues
            || self.reply_routes != previous.reply_routes
            || self.reply_routes_by_request != previous.reply_routes_by_request
            || self.worker_events != previous.worker_events
            || self.consumed_callbacks != previous.consumed_callbacks
            || self.retried_provider_turns != previous.retried_provider_turns
            || self.consumed_provider_turns != previous.consumed_provider_turns
            || self.unrelated_provider_turns != previous.unrelated_provider_turns
            || self.visible_room != previous.visible_room
            || self.spent_dialog_answers != previous.spent_dialog_answers
            || self.attention_episodes != previous.attention_episodes
            || self.attention_delivery != previous.attention_delivery
            || self.feishu != previous.feishu
            || self.history != previous.history
            || self.agents.len() != previous.agents.len()
        {
            return true;
        }
        self.agents.iter().any(|(id, agent)| {
            let Some(before) = previous.agents.get(id) else {
                return true;
            };
            let mut durable = agent.clone();
            durable.status_revision = before.status_revision;
            durable.busy_revision = before.busy_revision;
            durable.observed_at_ms = before.observed_at_ms;
            durable != *before
        })
    }

    pub(crate) fn is_pristine(&self) -> bool {
        self.next_id == 1 && self.launch_attempts.is_empty()
    }

    pub(crate) fn new() -> Self {
        Self {
            next_id: 1,
            next_status_revision: 1,
            launch_attempts: Arc::default(),
            rooms: BTreeMap::new(),
            agents: BTreeMap::new(),
            bots: BTreeMap::new(),
            retired_agents: BTreeMap::new(),
            requests: Default::default(),
            routing_before_ms: 0,
            queues: BTreeMap::new(),
            reply_routes: BTreeMap::new(),
            reply_routes_by_request: true,
            worker_events: BTreeMap::new(),
            consumed_callbacks: Arc::default(),
            consumed_callback_ids: BTreeSet::new(),
            consumed_dialog_fingerprints: BTreeSet::new(),
            consumed_provider_turns: BTreeSet::new(),
            retried_provider_turns: BTreeSet::new(),
            unrelated_provider_turns: BTreeSet::new(),
            visible_room: None,
            spent_dialog_answers: BTreeMap::new(),
            attention_episodes: BTreeSet::new(),
            attention_delivery: super::AttentionDelivery::default(),
            feishu: super::feishu::FeishuState::default(),
            history: Arc::default(),
            reconciled_archive_rooms: ReconciledArchiveRooms::default(),
        }
    }

    /// Moves guards a version 1 file stored in its own shapes into the
    /// current ones, so what was spent before the upgrade stays spent: callback
    /// ids are kept for good (their launch is unknown), and each fingerprint
    /// counts as observed now, so it stays spent for at least its remaining
    /// lifetime.
    pub(crate) fn adopt_version_one_guards(&mut self, now_ms: u64) {
        for id in std::mem::take(&mut self.consumed_callback_ids) {
            Arc::make_mut(&mut self.consumed_callbacks)
                .entry(id)
                .or_insert(None);
        }
        for token in std::mem::take(&mut self.consumed_dialog_fingerprints) {
            self.spent_dialog_answers
                .entry(fingerprint_digest(&token).to_owned())
                .or_insert(now_ms);
        }
    }

    pub(super) fn allocate_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    pub(crate) fn room(&self, id: RoomId) -> Option<&Room> {
        self.rooms.get(&id)
    }

    pub(crate) fn rooms(&self) -> impl Iterator<Item = &Room> {
        self.rooms.values()
    }

    pub(crate) fn agent(&self, id: AgentId) -> Option<&RoomAgent> {
        self.agents.get(&id)
    }

    pub(crate) fn agents(&self) -> impl Iterator<Item = &RoomAgent> {
        self.agents.values()
    }

    pub(crate) fn request(&self, id: RequestId) -> Option<&Request> {
        self.requests.get(&id).or_else(|| self.history.request(id))
    }

    /// Live requests only (excludes permanent `history.jsonl` archive).
    pub(crate) fn live_requests(&self) -> impl DoubleEndedIterator<Item = &Request> {
        self.requests.values()
    }

    /// Live and archived requests, in id order.
    ///
    /// Prefer `live_requests()`, `unsettled_requests()`, `recent_room_requests()`,
    /// or `requests_for_message()` on UI and coordinator hot paths.
    pub(crate) fn all_requests_including_archive(&self) -> impl Iterator<Item = &Request> {
        MergeById {
            newest_first: false,
            live: self.requests.values().peekable(),
            archived: self.history.requests.values().map(Arc::as_ref).peekable(),
        }
    }

    /// Only this room spends a bounded view's page budget, including archived records.
    pub(crate) fn recent_room_requests(
        &self,
        room: RoomId,
        before: u64,
    ) -> impl Iterator<Item = &Request> {
        MergeById {
            newest_first: true,
            live: self.requests.recent_room(room, before).peekable(),
            archived: self.history.recent_room_requests(room, before).peekable(),
        }
    }

    /// Live obligations only; reconciliation and save diagnostics must not
    /// traverse permanent archived history to find unfinished native turns.
    pub(crate) fn unsettled_requests(&self) -> impl Iterator<Item = &Request> {
        self.requests.values().filter(|request| !request.settled())
    }

    /// A message's recipients in request order, without rescanning permanent history.
    pub(crate) fn requests_for_message(&self, message: PromptId) -> impl Iterator<Item = &Request> {
        MergeById {
            newest_first: false,
            live: self
                .requests
                .range(RequestId(message.0.saturating_add(1))..)
                .map(|(_, request)| request)
                .take_while(move |request| request.prompt.id == message)
                .peekable(),
            archived: self.history.requests_for_message(message).peekable(),
        }
    }

    /// Live notices for `room` only (excludes permanent `history.jsonl` archive).
    pub(crate) fn live_notices(&self, room: RoomId) -> impl DoubleEndedIterator<Item = &Prompt> {
        self.rooms
            .get(&room)
            .into_iter()
            .flat_map(|room| room.notices.iter())
    }

    /// A room's archived then live notices, in id order.
    ///
    /// Prefer `live_notices()` on UI and coordinator hot paths.
    pub(crate) fn all_notices_including_archive(
        &self,
        room: RoomId,
    ) -> impl DoubleEndedIterator<Item = &Prompt> {
        self.history.room_notices(room).chain(
            self.rooms
                .get(&room)
                .into_iter()
                .flat_map(|room| room.notices.iter()),
        )
    }

    /// Whether `room` has a live or archived notice with `id`.
    pub(crate) fn has_notice(&self, room: RoomId, id: PromptId) -> bool {
        self.rooms.get(&room).is_some_and(|room| {
            room.notices
                .binary_search_by_key(&id, |notice| notice.id)
                .is_ok()
        }) || self
            .history
            .notices
            .get(&room)
            .is_some_and(|notices| notices.contains_key(&id))
    }

    /// Whether `id` appears as the prompt of any live or archived request.
    pub(crate) fn has_prompt_in_requests(&self, id: PromptId) -> bool {
        self.requests_for_message(id).next().is_some()
    }

    /// Live and archived requests bound to an attested `(agent, launch, session, turn)`.
    pub(crate) fn attested_turn_requests(
        &self,
        agent: AgentId,
        launch: &str,
        session: &Option<String>,
        turn: &str,
    ) -> Vec<&Request> {
        let mut matches: Vec<&Request> = self
            .live_requests()
            .filter(|request| {
                request.agent_id == agent
                    && request.trusted_start_bound
                    && request.expected_launch_id.as_deref() == Some(launch)
                    && request.provider_session_id == *session
                    && request.provider_turn_id.as_deref() == Some(turn)
            })
            .chain(
                self.history
                    .attested_turn_requests(agent, launch, session, turn),
            )
            .collect();
        matches.sort_by_key(|request| request.id);
        matches.dedup_by_key(|request| request.id);
        matches
    }

    /// Distinct visible prompts for `room` (live + archived), newest first, skipping
    /// hidden routing envelopes via the archived visible-prompt index.
    pub(crate) fn recent_visible_room_prompts(
        &self,
        room: RoomId,
        limit: Option<usize>,
    ) -> Vec<&Prompt> {
        let mut live_prompts: BTreeMap<PromptId, &Prompt> = BTreeMap::new();
        for request in self.requests.recent_room(room, u64::MAX) {
            if request.visible_in_history() {
                live_prompts
                    .entry(request.prompt.id)
                    .or_insert(&request.prompt);
            }
        }
        let mut live_iter = live_prompts.into_values().rev().peekable();
        let mut archived_iter = self.history.recent_visible_room_prompts(room).peekable();
        let mut out = Vec::new();
        let mut last_id = None;
        loop {
            if limit.is_some_and(|cap| out.len() >= cap) {
                break;
            }
            let next = match (live_iter.peek(), archived_iter.peek()) {
                (Some(live), Some(archived)) if archived.id > live.id => archived_iter.next(),
                (Some(_), _) => live_iter.next(),
                (None, _) => archived_iter.next(),
            };
            let Some(prompt) = next else { break };
            if last_id != Some(prompt.id) {
                last_id = Some(prompt.id);
                out.push(prompt);
            }
        }
        out
    }

    /// Copies ephemeral archive-reconciliation progress from `other` into `self`
    /// without mutating durable state or bumping revisions.
    pub(crate) fn retain_reconciliation_cache(&mut self, other: &Self) {
        self.reconciled_archive_rooms
            .absorb(&other.reconciled_archive_rooms);
    }

    /// O(1) signature of `room`'s prompt-recall sources (live + archived prompts,
    /// latest notice, and room latest_prompt) so Ctrl+T search caching ignores
    /// unrelated draft-only snapshot bumps while refreshing on any new prompt.
    pub(crate) fn room_prompt_cache_version(
        &self,
        room: RoomId,
    ) -> (
        usize,
        Option<RequestId>,
        usize,
        Option<PromptId>,
        Option<PromptId>,
        Option<PromptId>,
    ) {
        let live_count = self.requests.room_count(room);
        let live_last = self.requests.room_last_request_id(room);
        let (archived_count, archived_last) = self.history.visible_room_prompt_summary(room);
        let latest_prompt = self
            .rooms
            .get(&room)
            .and_then(|r| r.latest_prompt.as_ref().map(|p| p.id));
        let latest_notice = self
            .rooms
            .get(&room)
            .and_then(|r| r.notices.last().map(|p| p.id))
            .or_else(|| {
                self.history
                    .notices
                    .get(&room)
                    .and_then(|map| map.last_key_value().map(|(id, _)| *id))
            });
        (
            live_count,
            live_last,
            archived_count,
            archived_last,
            latest_prompt,
            latest_notice,
        )
    }

    pub(crate) fn history(&self) -> &Arc<History> {
        &self.history
    }

    #[cfg(test)]
    pub(crate) fn requests(&self) -> impl Iterator<Item = &Request> {
        self.all_requests_including_archive()
    }

    #[cfg(test)]
    pub(crate) fn notices(&self, room: RoomId) -> impl DoubleEndedIterator<Item = &Prompt> {
        self.all_notices_including_archive(room)
    }

    /// Settles `id` with `reply` for tests that still store an explicit answer.
    #[cfg(test)]
    pub(crate) fn finish_for_test(&mut self, id: RequestId, reply: &str, at_ms: u64) {
        let request = self.requests.get_mut(&id).expect("request");
        request.phase = super::RequestPhase::Completed;
        request.completed_at_ms = Some(at_ms);
        request.completed_reply = Some(super::types::CompletedReply {
            group: Some(request.group.unwrap_or(id)),
            content: super::PendingFinal {
                callback_id: format!("final-{}", id.0),
                text: reply.to_owned(),
                received_at_ms: at_ms,
                provider_session_id: None,
                provider_turn_id: None,
            },
        });
        let agent = request.agent_id;
        if let Some(queue) = self.queues.get_mut(&agent) {
            queue.retain(|queued| *queued != id);
        }
        if let Some(agent) = self.agents.get_mut(&agent) {
            if agent.current_request == Some(id) {
                agent.current_request = None;
            }
        }
    }

    /// Attaches the archive a store loaded beside `state.json`.
    pub(crate) fn with_history(mut self, history: Arc<History>) -> Self {
        self.history = history;
        self
    }
}

/// Two id-ordered request iterators merged into one id-ordered iterator.
struct MergeById<'a, L: Iterator<Item = &'a Request>, A: Iterator<Item = &'a Request>> {
    newest_first: bool,
    live: std::iter::Peekable<L>,
    archived: std::iter::Peekable<A>,
}

impl<'a, L: Iterator<Item = &'a Request>, A: Iterator<Item = &'a Request>> Iterator
    for MergeById<'a, L, A>
{
    type Item = &'a Request;

    fn next(&mut self) -> Option<&'a Request> {
        match (self.live.peek(), self.archived.peek()) {
            (Some(live), Some(archived)) if (archived.id < live.id) != self.newest_first => {
                self.archived.next()
            }
            (Some(_), _) => self.live.next(),
            (None, _) => self.archived.next(),
        }
    }
}

/// The digest a dialog fingerprint ends with; it names the fingerprint once spent.
fn fingerprint_digest(fingerprint: &str) -> &str {
    fingerprint.rsplit('.').next().unwrap_or(fingerprint)
}

pub(super) fn normalized_name(name: &str) -> Result<String, ModelError> {
    let name = name.trim();
    if name.is_empty() {
        Err(ModelError::InvalidName)
    } else {
        Ok(name.to_owned())
    }
}

impl Default for BusState {
    fn default() -> Self {
        Self::new()
    }
}

/// Keep the existing JSON map while sharing its in-memory keys across snapshots.
mod callback_keys {
    use super::{Arc, BTreeMap};
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    type Keys = BTreeMap<String, Option<String>>;

    pub(super) fn serialize<S: Serializer>(
        keys: &Arc<Keys>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        keys.as_ref().serialize(serializer)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<Arc<Keys>, D::Error> {
        Keys::deserialize(deserializer).map(Arc::new)
    }
}
