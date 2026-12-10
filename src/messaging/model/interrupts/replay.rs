//! Requeue unfinished Claude work ahead of its interrupting send.
use super::{
    AbortedPayload, AgentId, BusState, ModelError, RequestId, RuntimeStatus, SendInterrupt,
};

impl BusState {
    pub(crate) fn can_replay_interrupted_turn(&self, agent: AgentId) -> bool {
        self.agents.get(&agent).is_some_and(|owner| {
            owner.provider.uses_claude_harness()
                && owner.provider_retry.is_none()
                && owner
                    .current_request
                    .and_then(|id| self.request(id))
                    .is_some_and(|request| {
                        !request.restart_continuation && request.pending_final.is_none()
                    })
        })
    }

    /// Carry unfinished requests into the replacement's reply group. Claude
    /// retains submitted messages in its transcript when the response stops.
    pub(crate) fn requeue_interrupted_turn(
        &mut self,
        agent: AgentId,
        replacement: RequestId,
        now_ms: u64,
    ) -> Result<(), ModelError> {
        let lead = self
            .agent(agent)
            .ok_or(ModelError::UnknownAgent(agent))?
            .current_request
            .ok_or(ModelError::InvalidTransition)?;
        let pending: Vec<_> = std::iter::once(lead)
            .chain(self.group_members(lead))
            .filter(|id| self.request(*id).is_some_and(|request| !request.settled()))
            .collect();
        let started = self.requests[&lead].trusted_start_bound;
        let replay_when_returned = started && !self.requests[&lead].settled();
        let payload = self.requests[&lead].submitted_payload.clone();
        // Even an explicitly answered request can still anchor a native turn.
        // Its old callbacks must not attach to the replacement.
        if self.requests[&lead].settled() {
            self.retire_provider_turn(lead);
        }
        for id in pending {
            let previous = &self.requests[&id];
            // A coalesced member was in the lead's same submitted payload.
            // Native steering needs its own Started proof.
            let committed = previous.trusted_start_bound || started && !previous.steered;
            let prior_latency = committed.then(|| previous.latency.clone());
            let row = self.reset_request_for_replay(id, now_ms);
            if let Some(mut latency) = prior_latency {
                latency.reply_captured_at_ms = None;
                row.latency = latency;
            }
            row.phase = super::RequestPhase::Active;
            row.group = Some(replacement);
            row.trusted_start_bound = committed;
            row.interrupt_replay_before = Some(replacement);
            row.interrupt_carried_by = None;
            row.interrupt_delivery = false;
            row.bound_turn_activity = None;
            row.delivery_epoch = None;
            row.send_interrupt_claim = None;
        }
        let owner = self
            .agents
            .get_mut(&agent)
            .ok_or(ModelError::UnknownAgent(agent))?;
        owner.current_request = None;
        owner.interrupt_pending = false;
        if let Some(payload) = payload {
            owner.autonomous_stop.aborted_payload = Some(AbortedPayload {
                request_id: lead,
                payload,
                replay_when_returned,
                cleared: false,
            });
        }
        Ok(())
    }

    pub(in crate::messaging::model) fn interrupt_group(&self, lead: RequestId) -> Vec<RequestId> {
        self.group_members(lead)
            .into_iter()
            .filter(|id| self.requests[id].interrupt_replay_before == Some(lead))
            .collect()
    }

    pub(in crate::messaging::model) fn close_interrupt_groups(
        &mut self,
        retired: impl Fn(RequestId) -> bool,
        now: u64,
    ) {
        for row in self.requests.values_mut().filter(|row| {
            !row.settled()
                && row.group.is_some_and(|lead| {
                    (row.interrupt_replay_before == Some(lead)
                        || row.interrupt_carried_by == Some(lead))
                        && retired(lead)
                })
        }) {
            row.phase = super::RequestPhase::Abandoned;
            row.failure_reason = Some(super::INTERRUPTED.into());
            row.completed_at_ms = Some(now);
        }
    }

    pub(crate) fn interrupt_group_payload(&mut self, lead: RequestId) -> Option<String> {
        if self.requests.get(&lead)?.restart_continuation {
            return None;
        }
        let mut parts = self.interrupt_group(lead);
        if parts.is_empty() {
            return None;
        }
        parts.retain(|id| {
            let member = &self.requests[id];
            !member.trusted_start_bound && !member.settled()
        });
        let text = if parts.is_empty() {
            self.render_request_payload(lead)?
        } else {
            parts.push(lead);
            self.render_coalesced_payload(&parts)
        };
        self.requests.get_mut(&lead)?.submitted_payload = Some(text.clone());
        Some(text)
    }

    pub(in crate::messaging::model) fn interrupted_batch(
        &self,
        following: &[RequestId],
        replacement: RequestId,
    ) -> Vec<RequestId> {
        // The stopped requests are adjacent to the replacing send, even
        // when their original delivery lanes or conversation rooms differ.
        let mut replay: Vec<_> = following
            .iter()
            .copied()
            .take_while(|id| self.requests[id].interrupt_replay_before == Some(replacement))
            .collect();
        if following.get(replay.len()) == Some(&replacement) {
            replay.push(replacement);
        }
        replay
    }

    pub(in crate::messaging::model) fn finish_interrupt_replay(&mut self, lead: RequestId) {
        let members: Vec<_> = self
            .requests
            .values()
            .filter(|row| {
                row.interrupt_replay_before.is_some() && (row.id == lead || row.group == Some(lead))
            })
            .map(|row| row.id)
            .collect();
        for member in members {
            let row = self.requests.get_mut(&member).expect("live member");
            if row.interrupt_replay_before.take() == Some(lead) && row.group == Some(lead) {
                row.interrupt_carried_by = Some(lead);
            }
        }
    }

    pub(crate) fn claude_autonomous_interrupt_target(
        &self,
        recipient: AgentId,
    ) -> Option<SendInterrupt> {
        let owner = self.agent(recipient)?;
        if !owner.provider.uses_claude_harness()
            || owner.current_request.is_some()
            || owner.status != RuntimeStatus::Working
            || !owner.autonomous_stop.task_notification_running()
            || owner.dialog
            || owner.deletion_pending
            || owner.session_binding_invalidated
        {
            return None;
        }
        let target = self.send_interrupt_target(recipient)?;
        (target.provider_turn_id.is_some()
            && !self.send_interrupt_already_claimed(recipient, &target))
        .then_some(target)
    }
}
