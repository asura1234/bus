//! Derived O(1)/O(delta) indexes attached to `History` so snapshot observers,
//! idle-worker checks, prompt recall, and legacy recovery avoid O(N_history) scans.
use super::{AgentId, Author, Prompt, PromptId, Request, RequestId, RoomId};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

static NEXT_LINEAGE_ID: AtomicU64 = AtomicU64::new(1);

fn fresh_lineage() -> u64 {
    NEXT_LINEAGE_ID.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) struct AgentHistorySummary {
    pub(super) latest_message_at: u64,
    pub(super) has_completed: bool,
    pub(super) last_request: Option<RequestId>,
    pub(super) max_submitted_at_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub(super) struct ArchiveIndexes {
    /// Monotonic lineage token shared across append-only clones of a `History`,
    /// rotated on replacement/clear so `newly_archived_*_since` verifies
    /// append-only lineage in O(1) without scanning `request_order`.
    lineage: u64,
    pub(super) request_order: Vec<RequestId>,
    pub(super) notice_order: Vec<(RoomId, PromptId)>,
    /// Per room, distinct visible archived prompt IDs (with one representative
    /// request ID) in PromptId order.
    pub(super) visible_room_prompts: BTreeMap<RoomId, BTreeMap<PromptId, RequestId>>,
    /// Per agent, archived request summary for O(1) idle-worker & superseded checks.
    pub(super) agent_summaries: BTreeMap<AgentId, AgentHistorySummary>,
    /// Per room, archived idle-agent alert rosters for O(1) deduplication.
    pub(super) idle_alert_rosters: BTreeMap<RoomId, BTreeSet<BTreeSet<AgentId>>>,
    /// Per room, latest archived Bus "Restarted " timestamp (ms).
    pub(super) latest_restart_ms: BTreeMap<RoomId, u64>,
    /// Archived requests indexed by attested `(agent, launch, session, turn)` for
    /// O(1) late-callback lookup on archived MASTER turns.
    pub(super) attested_turns: BTreeMap<(AgentId, String, Option<String>, String), Vec<RequestId>>,
    /// Archived abandoned no-reply requests (excluding deliberate stops) indexed
    /// by `(room_id, settled_at_ms, request_id)` for O(eligible) legacy/room backfill.
    pub(super) abandoned_outcomes: BTreeMap<(RoomId, u64, RequestId), ()>,
}

impl PartialEq for ArchiveIndexes {
    fn eq(&self, other: &Self) -> bool {
        self.request_order == other.request_order
            && self.notice_order == other.notice_order
            && self.visible_room_prompts == other.visible_room_prompts
            && self.agent_summaries == other.agent_summaries
            && self.idle_alert_rosters == other.idle_alert_rosters
            && self.latest_restart_ms == other.latest_restart_ms
            && self.attested_turns == other.attested_turns
            && self.abandoned_outcomes == other.abandoned_outcomes
    }
}

impl Eq for ArchiveIndexes {}

fn settled_at_ms(request: &Request) -> u64 {
    request
        .completed_at_ms
        .unwrap_or(request.prompt.submitted_at_ms)
}

fn is_deliberate_stop(request: &Request) -> bool {
    matches!(
        request.failure_reason.as_deref(),
        Some(super::INTERRUPTED | super::agents::AGENT_DELETED | "room_deleted")
    )
}

impl ArchiveIndexes {
    fn ensure_lineage(&mut self) {
        if self.lineage == 0 {
            self.lineage = fresh_lineage();
        }
    }

    pub(super) fn same_append_lineage(&self, older: &Self) -> bool {
        self.lineage != 0 && self.lineage == older.lineage
    }

    pub(super) fn record_request(
        &mut self,
        request: &Request,
        replaced: Option<&Request>,
        messages: &BTreeMap<(PromptId, RequestId), Arc<Request>>,
    ) {
        self.ensure_lineage();
        if let Some(previous) = replaced {
            // Replacement breaks strict append-only prefix identity.
            self.lineage = fresh_lineage();
            self.abandoned_outcomes.remove(&(
                previous.room_id,
                settled_at_ms(previous),
                previous.id,
            ));
            if previous.prompt.id != request.prompt.id
                || previous.room_id != request.room_id
                || !request.visible_in_history()
            {
                self.repair_visible_prompt_after_replace(previous, messages);
            }
        } else {
            self.request_order.push(request.id);
        }
        if request.visible_in_history() {
            self.visible_room_prompts
                .entry(request.room_id)
                .or_default()
                .entry(request.prompt.id)
                .or_insert(request.id);
        }
        let msg_at = request
            .completed_at_ms
            .map_or(request.prompt.submitted_at_ms, |completed| {
                completed.max(request.prompt.submitted_at_ms)
            });
        let summary = self.agent_summaries.entry(request.agent_id).or_default();
        summary.latest_message_at = summary.latest_message_at.max(msg_at);
        summary.max_submitted_at_ms = summary
            .max_submitted_at_ms
            .max(request.prompt.submitted_at_ms);
        if request.phase == super::RequestPhase::Completed {
            summary.has_completed = true;
        }
        if summary.last_request.is_none_or(|prev| request.id > prev) {
            summary.last_request = Some(request.id);
        }
        if request.prompt.author == Author::Bus && !request.prompt.idle_agent_ids.is_empty() {
            self.idle_alert_rosters
                .entry(request.room_id)
                .or_default()
                .insert(request.prompt.idle_agent_ids.clone());
        }
        if request.prompt.author == Author::Bus && request.prompt.text.starts_with("Restarted ") {
            let entry = self.latest_restart_ms.entry(request.room_id).or_insert(0);
            *entry = (*entry).max(request.prompt.submitted_at_ms);
        }
        if request.trusted_start_bound {
            if let (Some(launch), Some(turn)) = (
                request.expected_launch_id.as_ref(),
                request.provider_turn_id.as_ref(),
            ) {
                let key = (
                    request.agent_id,
                    launch.clone(),
                    request.provider_session_id.clone(),
                    turn.clone(),
                );
                let ids = self.attested_turns.entry(key).or_default();
                if !ids.contains(&request.id) {
                    ids.push(request.id);
                }
            }
        }
        if request.phase == super::RequestPhase::Abandoned
            && request.reply().is_none()
            && !is_deliberate_stop(request)
        {
            self.abandoned_outcomes
                .insert((request.room_id, settled_at_ms(request), request.id), ());
        }
    }

    fn repair_visible_prompt_after_replace(
        &mut self,
        previous: &Request,
        messages: &BTreeMap<(PromptId, RequestId), Arc<Request>>,
    ) {
        let Some(room_prompts) = self.visible_room_prompts.get_mut(&previous.room_id) else {
            return;
        };
        if room_prompts.get(&previous.prompt.id) != Some(&previous.id) {
            return;
        }
        let survivor = messages
            .range((previous.prompt.id, RequestId(0))..=(previous.prompt.id, RequestId(u64::MAX)))
            .map(|(_, req)| req.as_ref())
            .find(|req| req.room_id == previous.room_id && req.visible_in_history())
            .map(|req| req.id);
        match survivor {
            Some(id) => {
                room_prompts.insert(previous.prompt.id, id);
            }
            None => {
                room_prompts.remove(&previous.prompt.id);
                if room_prompts.is_empty() {
                    self.visible_room_prompts.remove(&previous.room_id);
                }
            }
        }
    }

    pub(super) fn record_notice(&mut self, room: RoomId, prompt: &Prompt, replaced: bool) {
        self.ensure_lineage();
        if prompt.author == Author::Bus && prompt.text.starts_with("Restarted ") {
            let entry = self.latest_restart_ms.entry(room).or_insert(0);
            *entry = (*entry).max(prompt.submitted_at_ms);
        }
        if replaced {
            self.lineage = fresh_lineage();
        } else {
            self.notice_order.push((room, prompt.id));
        }
    }

    pub(super) fn clear_requests(
        &mut self,
        notices: &BTreeMap<RoomId, BTreeMap<PromptId, Arc<Prompt>>>,
    ) {
        self.lineage = fresh_lineage();
        self.request_order.clear();
        self.visible_room_prompts.clear();
        self.agent_summaries.clear();
        self.idle_alert_rosters.clear();
        self.attested_turns.clear();
        self.abandoned_outcomes.clear();
        self.latest_restart_ms.clear();
        for (&room, room_notices) in notices {
            for prompt in room_notices.values() {
                if prompt.author == Author::Bus && prompt.text.starts_with("Restarted ") {
                    let entry = self.latest_restart_ms.entry(room).or_insert(0);
                    *entry = (*entry).max(prompt.submitted_at_ms);
                }
            }
        }
    }
}
