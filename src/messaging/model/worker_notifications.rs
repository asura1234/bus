//! One batching/queue owner for replies and other worker events.
use super::{
    reply_routing::{reply_key, ReplyRoute},
    request_outcomes::WORKER_NOTICE_WITHDRAWN,
    worker_events::{preview, WorkerEventKind},
    AgentId, Author, BusState, Draft, ModelError, PromptId, Request, RequestId, RequestPhase,
    RoomId,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
enum Key {
    Reply(Vec<RequestId>),
    Event(String),
}
struct Part {
    key: Key,
    worker: AgentId,
    recipient: AgentId,
    room: RoomId,
    at: u64,
    text: String,
    waited: bool,
}

impl BusState {
    pub(crate) fn route_worker_replies(
        &mut self,
        now_ms: u64,
        waited: &BTreeSet<PromptId>,
    ) -> Result<bool, ModelError> {
        let mut changed = self.retain_worker_outcomes(now_ms);
        changed |= self.drop_duplicate_reply_wakes(now_ms)?;
        let mut batches: BTreeMap<(AgentId, AgentId, RoomId), Vec<Part>> = BTreeMap::new();
        for part in self
            .notification_parts(None, waited)
            .into_iter()
            .filter(|p| !p.waited)
        {
            batches
                .entry((part.worker, part.recipient, part.room))
                .or_default()
                .push(part);
        }
        for ((worker, recipient, room), parts) in batches {
            if parts.iter().all(|p| now_ms < p.at.saturating_add(2_000)) {
                continue;
            }
            let queued = self
                .live_requests()
                .find(|r| {
                    r.phase == RequestPhase::Queued
                        && r.prompt.author == Author::Agent(worker)
                        && r.agent_id == recipient
                        && r.room_id == room
                        && self.is_reply_notification(r.id)
                        && now_ms <= r.prompt.submitted_at_ms.saturating_add(2_000)
                })
                .map(|r| r.id);
            let notice = if let Some(id) = queued {
                id
            } else {
                let text = Self::notification_text(&parts);
                self.submit_bus_message_with(
                    room,
                    Draft {
                        text,
                        files: vec![],
                        recipient_ids: [recipient].into(),
                    },
                    Author::Agent(worker),
                    now_ms,
                    false,
                )?[0]
            };
            for part in parts {
                match part.key {
                    Key::Reply(keys) => {
                        for key in keys {
                            self.reply_routes.insert(key, ReplyRoute::Routed(notice));
                        }
                    }
                    Key::Event(key) => {
                        if let Some(event) = self.worker_events.get_mut(&key) {
                            event.route = ReplyRoute::Routed(notice);
                        }
                    }
                }
            }
            self.refresh_worker_notification(notice, now_ms)?;
            changed = true;
        }
        Ok(changed)
    }

    /// A captured reply the worker already sent for this request is not posted
    /// again as `Reply to message`. A final whose body was sent the same way is
    /// not posted as `Turn final`. A route that still points at a queued notice
    /// is withdrawn and that notice is rebuilt.
    fn drop_duplicate_reply_wakes(&mut self, now_ms: u64) -> Result<bool, ModelError> {
        let mut notices = BTreeSet::new();
        let mut changed = false;
        let stored: BTreeSet<_> = self
            .live_requests()
            .filter(|request| {
                self.orchestrator_final_to_worker(request)
                    || self.reply_needs_ack(request) && self.captured_reply_already_sent(request)
            })
            .map(|request| (reply_key(request), request.prompt.author.clone()))
            .collect();
        let keys: Vec<_> = if stored.is_empty() {
            vec![]
        } else {
            self.live_requests()
                .filter(|request| {
                    request.reply().is_some()
                        && stored.contains(&(reply_key(request), request.prompt.author.clone()))
                })
                .map(|request| request.id)
                .collect()
        };
        for key in keys {
            if self.withdraw_reply_route(key, &mut notices) {
                changed = true;
            }
        }
        let finals: Vec<_> = self
            .worker_events
            .iter()
            .filter(|(_, event)| event.kind == WorkerEventKind::Final)
            .map(|(key, event)| (key.clone(), event.clone()))
            .collect();
        let finals: Vec<String> = finals
            .into_iter()
            .filter(|(_, event)| self.event_pending(event) && self.final_has_explicit_copy(event))
            .map(|(key, _)| key)
            .collect();
        for key in finals {
            if let Some(event) = self.worker_events.get_mut(&key) {
                notices.extend(event.route.notification());
                event.route = ReplyRoute::Seen;
                changed = true;
            }
        }
        for notice in notices {
            self.refresh_worker_notification(notice, now_ms)?;
        }
        Ok(changed)
    }

    /// See a reply route that has not been delivered. A settled notice stays.
    fn withdraw_reply_route(&mut self, key: RequestId, notices: &mut BTreeSet<RequestId>) -> bool {
        let route = self.reply_routes.get(&key).copied();
        let withdraw = match route {
            None | Some(ReplyRoute::Pending) => true,
            Some(ReplyRoute::Routed(id)) => {
                self.request(id).is_some_and(|notice| !notice.settled())
            }
            Some(ReplyRoute::Seen) => false,
        };
        if !withdraw {
            return false;
        }
        if let Some(ReplyRoute::Routed(id)) = route {
            notices.insert(id);
        }
        self.reply_routes.insert(key, ReplyRoute::Seen);
        true
    }

    fn notification_parts(
        &self,
        notice: Option<RequestId>,
        waited: &BTreeSet<PromptId>,
    ) -> Vec<Part> {
        let mut parts = Vec::new();
        let mut replies: BTreeMap<(RequestId, Author), Vec<&Request>> = BTreeMap::new();
        for request in self.live_requests().filter(|r| self.reply_needs_ack(r)) {
            let key = request.id;
            if selected(
                self.reply_routes
                    .get(&key)
                    .copied()
                    .unwrap_or(ReplyRoute::Pending),
                notice,
            ) {
                replies
                    .entry((reply_key(request), request.prompt.author.clone()))
                    .or_default()
                    .push(request);
            }
        }
        for group in replies.into_values() {
            let source = group[0];
            let (Some(reply), Some(recipient)) = (source.reply(), self.reply_recipient(source))
            else {
                continue;
            };
            let messages = group
                .iter()
                .map(|r| r.prompt.id.0)
                .collect::<BTreeSet<_>>()
                .into_iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(Part {
                key: Key::Reply(group.iter().map(|request| request.id).collect()),
                worker: source.agent_id,
                recipient,
                room: source.room_id,
                at: source.completed_at_ms.unwrap_or(reply.received_at_ms),
                text: format!(
                    "Reply to message {messages} (request {}).\n{}",
                    source.id.0,
                    preview(
                        &reply.text,
                        &format!("bus message status {}", source.prompt.id.0)
                    )
                ),
                waited: group.iter().any(|r| waited.contains(&r.prompt.id)),
            });
        }
        for (key, event) in &self.worker_events {
            if !selected(event.route, notice) {
                continue;
            }
            // Refresh a routed event using its original destination, even if
            // its worker has since been deleted.
            let Some(recipient) = notice
                .and_then(|id| self.request(id).map(|request| request.agent_id))
                .or_else(|| self.worker_orchestrator(event.agent))
            else {
                continue;
            };
            let author_waits = matches!(event.kind, WorkerEventKind::Outcome)
                && !waited.is_empty()
                && self.live_requests().any(|r| {
                    event.group == Some(reply_key(r))
                        && self.reply_orchestrator(r).is_some()
                        && waited.contains(&r.prompt.id)
                });
            parts.push(Part {
                key: Key::Event(key.clone()),
                worker: event.agent,
                recipient,
                room: event.room,
                at: event.at_ms,
                text: event.text.clone(),
                waited: author_waits,
            });
        }
        parts.sort_by_key(|p| p.at);
        parts
    }

    fn notification_text(parts: &[Part]) -> String {
        let mut text = String::new();
        let room = parts.first().map_or(RoomId(0), |p| p.room);
        for (index, part) in parts.iter().enumerate() {
            if text.chars().count() + part.text.chars().count() > 3_500 {
                text.push_str(&format!(
                    "\n{} more events. Full details: bus history --room {}",
                    parts.len() - index,
                    room.0
                ));
                break;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&part.text);
        }
        text
    }

    /// A routed notice made only of no-reply outcomes. A reply, late final, or
    /// exit in the same notice stays deliverable and keeps the short header.
    pub(super) fn outcome_only_notice(&self, id: RequestId) -> bool {
        if self
            .reply_routes
            .values()
            .any(|route| route.notification() == Some(id))
        {
            return false;
        }
        let mut matched = false;
        for event in self.worker_events.values() {
            if event.route.notification() != Some(id) {
                continue;
            }
            if !matches!(event.kind, WorkerEventKind::Outcome | WorkerEventKind::Idle) {
                return false;
            }
            matched = true;
        }
        matched
    }

    /// A post-flush acknowledgement can remove one component without erasing
    /// another event sharing its queued message. Submitted payloads are immutable.
    pub(super) fn refresh_worker_notification(
        &mut self,
        notice: RequestId,
        now_ms: u64,
    ) -> Result<(), ModelError> {
        let Some(request) = self
            .request(notice)
            .filter(|r| r.phase == RequestPhase::Queued)
        else {
            return Ok(());
        };
        if !matches!(request.prompt.author, Author::Agent(_)) {
            return Ok(());
        }
        let parts = self.notification_parts(Some(notice), &BTreeSet::new());
        if parts.is_empty() {
            self.recover_idle_request(notice, now_ms)?;
            if let Some(request) = self.requests.get_mut(&notice) {
                request.failure_reason = Some(WORKER_NOTICE_WITHDRAWN.into());
            }
        } else {
            let text = Self::notification_text(&parts);
            if let Some(request) = self.requests.get_mut(&notice) {
                request.prompt.text = text;
            }
        }
        Ok(())
    }

    pub(crate) fn worker_events_for(&self, request: &Request) -> Vec<(String, String)> {
        self.worker_events
            .iter()
            .filter(|(_, event)| event.group == Some(reply_key(request)))
            .map(|(key, event)| (key.clone(), event.text.clone()))
            .collect()
    }

    pub(crate) fn worker_outcomes_for(&self, request: &Request) -> Vec<(String, String)> {
        if self.reply_orchestrator(request).is_none() {
            return vec![];
        }
        self.worker_events
            .iter()
            .filter(|(_, event)| {
                event.group == Some(reply_key(request))
                    && event.route != ReplyRoute::Seen
                    && matches!(event.kind, WorkerEventKind::Outcome | WorkerEventKind::Idle)
            })
            .map(|(key, event)| (key.clone(), event.text.clone()))
            .collect()
    }

    pub(crate) fn see_worker_outcomes(
        &mut self,
        request: RequestId,
        author: AgentId,
        keys: &[String],
        now_ms: u64,
    ) -> Result<(), ModelError> {
        let source = self
            .request(request)
            .ok_or(ModelError::UnknownRequest(request))?;
        if self.reply_orchestrator(source) != Some(author) || keys.is_empty() {
            return Err(ModelError::InvalidTransition);
        }
        let group = reply_key(source);
        for key in keys {
            if self.worker_events.get(key).is_none_or(|event| {
                event.group != Some(group)
                    || !matches!(event.kind, WorkerEventKind::Outcome | WorkerEventKind::Idle)
            }) {
                return Err(ModelError::InvalidTransition);
            }
        }
        let mut notices = BTreeSet::new();
        for key in keys {
            if let Some(event) = self.worker_events.get_mut(key) {
                notices.extend(event.route.notification());
                event.route = ReplyRoute::Seen;
            }
        }
        for notice in notices {
            self.refresh_worker_notification(notice, now_ms)?;
        }
        Ok(())
    }
}

fn selected(route: ReplyRoute, notice: Option<RequestId>) -> bool {
    match notice {
        Some(id) => route == ReplyRoute::Routed(id),
        None => route == ReplyRoute::Pending,
    }
}
