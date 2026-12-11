//! Persisted reply-route records. A turn final is stored on its own request
//! by settlement and is never forwarded as a new message; nothing waits on a
//! reply wake.
use super::{AgentId, Author, BusState, ModelError, Request, RequestId};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum ReplyRoute {
    Pending,
    Routed(RequestId),
    Seen,
}

impl ReplyRoute {
    pub(super) fn notification(self) -> Option<RequestId> {
        match self {
            Self::Routed(id) => Some(id),
            Self::Pending | Self::Seen => None,
        }
    }
}

impl BusState {
    /// Capture responsibility before retiring routing metadata. Permanent audit
    /// records below the recovery floor must not become new work on restart.
    pub(super) fn retain_unrouted_worker_replies(&mut self) -> bool {
        let pending: BTreeSet<_> = self
            .live_requests()
            .filter(|r| self.reply_needs_ack(r))
            .map(|request| request.id)
            .filter(|key| !self.reply_routes.contains_key(key))
            .collect();
        let changed = !pending.is_empty();
        self.reply_routes
            .extend(pending.into_iter().map(|key| (key, ReplyRoute::Pending)));
        changed
    }

    /// Reply wakes are ordinary messages to the original stable author ID.
    /// A wake's captured final must not bounce back automatically; an explicit
    /// recipient answer is still an intentional reply.
    pub(super) fn reply_recipient(&self, request: &Request) -> Option<AgentId> {
        let Author::Agent(author) = request.prompt.author else {
            return None;
        };
        let author = self.agent(author)?;
        let worker = self.agent(request.agent_id)?;
        let room = self.room(request.room_id)?;
        let captured_wake = request.bus_generated
            && request
                .completed_reply
                .as_ref()
                .is_some_and(|reply| reply.group.is_some());
        (!captured_wake
            && !self.orchestrator_final_to_worker(request)
            && author.id != worker.id
            && !author.deletion_pending
            && !worker.deletion_pending
            && !room.deletion_pending)
            .then_some(author.id)
    }

    pub(super) fn orchestrator_final_to_worker(&self, request: &Request) -> bool {
        self.worker_woken_orchestrator(request)
            && request
                .completed_reply
                .as_ref()
                .is_some_and(|reply| reply.group.is_some())
    }

    pub(crate) fn worker_woken_orchestrator(&self, request: &Request) -> bool {
        self.worker_author(&request.prompt.author)
            && self
                .agent(request.agent_id)
                .is_some_and(|agent| agent.orchestrates.is_some())
    }

    fn worker_author(&self, author: &Author) -> bool {
        let Author::Agent(id) = author else {
            return false;
        };
        self.agent(*id)
            .map(|agent| agent.orchestrates)
            .or_else(|| self.retired_agent(*id).map(|agent| agent.orchestrates))
            .is_some_and(|orchestrates| orchestrates.is_none())
    }

    /// Old routes belonged only to the room orchestrator, but used a group's
    /// lead ID even when that lead was authored by the developer or a peer.
    pub(crate) fn upgrade_requester_reply_routes(&mut self) {
        if self.reply_routes_by_request {
            return;
        }
        let routes = std::mem::take(&mut self.reply_routes);
        for (group, route) in routes {
            let keys: Vec<_> = self
                .all_requests_including_archive()
                .filter(|request| {
                    reply_key(request) == group
                        && request.reply().is_some()
                        && self.reply_orchestrator(request).is_some()
                })
                .map(|request| request.id)
                .collect();
            for key in keys {
                self.reply_routes.insert(key, route);
            }
        }
        self.reply_routes_by_request = true;
    }

    pub(super) fn reply_orchestrator(&self, request: &Request) -> Option<AgentId> {
        let worker = self.agent(request.agent_id)?;
        let room = self.room(request.room_id)?;
        let orchestrator = self.orchestrator_of(room.id)?;
        (!request.bus_generated
            && request.prompt.author == Author::Agent(orchestrator.id)
            && worker.room_id == room.id
            && worker.id != orchestrator.id
            && !worker.deletion_pending
            && !orchestrator.deletion_pending
            && !room.deletion_pending)
            .then_some(orchestrator.id)
    }

    /// A reply is just another message. Nothing forwards it or waits on an ack.
    pub(crate) fn reply_needs_ack(&self, _request: &Request) -> bool {
        false
    }

    pub(crate) fn is_reply_notification(&self, request: RequestId) -> bool {
        self.reply_routes
            .values()
            .any(|route| route.notification() == Some(request))
            || self
                .worker_events
                .values()
                .any(|event| event.route.notification() == Some(request))
    }

    pub(crate) fn reply_delivery_pending(&self, request: &Request) -> bool {
        match self.reply_routes.get(&request.id) {
            Some(ReplyRoute::Pending) => self.reply_needs_ack(request),
            Some(ReplyRoute::Routed(id)) => {
                self.request(*id).is_some_and(|notice| !notice.settled())
            }
            Some(ReplyRoute::Seen) | None => false,
        }
    }

    /// A status read never marks a reply seen: only a waiter that already
    /// flushed the reply and names its original author may suppress the wake.
    pub(crate) fn see_worker_reply(
        &mut self,
        request: RequestId,
        author: AgentId,
        now_ms: u64,
    ) -> Result<(), ModelError> {
        let source = self
            .request(request)
            .ok_or(ModelError::UnknownRequest(request))?;
        if self.reply_recipient(source) != Some(author) || source.reply().is_none() {
            return Err(ModelError::InvalidTransition);
        }
        let group = reply_key(source);
        let keys: Vec<_> = self
            .live_requests()
            .filter(|member| {
                reply_key(member) == group
                    && member.prompt.author == Author::Agent(author)
                    && member.reply().is_some()
            })
            .map(|member| member.id)
            .collect();
        let mut notices = BTreeSet::new();
        for key in keys {
            notices.extend(
                self.reply_routes
                    .get(&key)
                    .and_then(|route| route.notification()),
            );
            self.reply_routes.insert(key, ReplyRoute::Seen);
        }
        for notice in notices {
            self.refresh_worker_notification(notice, now_ms)?;
        }
        Ok(())
    }
}

pub(super) fn reply_key(request: &Request) -> RequestId {
    request.reply_key()
}
