//! Settlement of steering after the lead turn has ended.
use super::{AgentId, BusState, RecordedTurnEnd, Request, RequestId, RequestPhase, RuntimeStatus};
use crate::messaging::model::{Provider, DELIVERED_STALL_MS};

impl BusState {
    /// Recover transcript-proven follow-ups while the accepted final is still
    /// being processed. Leave any unproven inputs for the normal Idle boundary.
    pub(crate) fn recover_pending_steered_answers(
        &mut self,
        agent: AgentId,
        now_ms: u64,
        recorded_end: impl FnMut(&Self, &Request) -> Option<RecordedTurnEnd>,
    ) {
        let Some(lead) = self.pending_steering_lead(agent) else {
            return;
        };
        let members = self.group_members(lead.id);
        if !self.recover_recorded_steering(&lead, &members, now_ms, recorded_end) {
            let _ = self.complete_pending_final(agent, now_ms);
        }
    }

    fn pending_steering_lead(&self, agent: AgentId) -> Option<Request> {
        let lead = self.agents.get(&agent)?.current_request?;
        self.requests
            .get(&lead)
            .filter(|request| {
                request.phase == RequestPhase::Completed && request.pending_final.is_some()
            })
            .cloned()
    }

    /// Returns whether any members still await turn ownership proof.
    fn recover_recorded_steering(
        &mut self,
        lead: &Request,
        members: &[RequestId],
        now_ms: u64,
        mut recorded_end: impl FnMut(&Self, &Request) -> Option<RecordedTurnEnd>,
    ) -> bool {
        for id in members {
            let Some(member) = self.requests.get(id).filter(|m| !m.settled()).cloned() else {
                continue;
            };
            let recorded = recorded_end(self, &member);
            self.recover_steered_answer(lead, &member, members, recorded, now_ms);
        }
        members
            .iter()
            .any(|id| self.requests.get(id).is_some_and(|m| !m.settled()))
    }

    /// Reconcile unclaimed steering after this tick's hooks. Native Idle is
    /// an end boundary, never evidence that input shared the previous answer.
    pub(crate) fn settle_unclaimed_steering(
        &mut self,
        agent: AgentId,
        now_ms: u64,
        mut recorded_end: impl FnMut(&Request) -> Option<RecordedTurnEnd>,
    ) -> bool {
        let Some(owner) = self.agents.get(&agent).filter(|a| {
            matches!(a.status, RuntimeStatus::Idle | RuntimeStatus::Unavailable)
                && !a.dialog
                && a.provider_retry
                    .as_ref()
                    .is_none_or(|h| a.current_request != Some(h.lead))
                && !a.deletion_pending
                && !a.session_binding_invalidated
        }) else {
            return false;
        };
        let Some(lead) = self.pending_steering_lead(agent) else {
            return false;
        };
        // Kimi can start an already submitted next turn after an Idle poll.
        // Reuse the submission stall bound; polling cannot renew this window.
        let retain_until =
            (owner.provider == Provider::Kimi && owner.status == RuntimeStatus::Idle).then(|| {
                lead.completed_at_ms
                    .unwrap_or(now_ms)
                    .max(owner.status_since_ms)
                    .saturating_add(DELIVERED_STALL_MS)
            });
        let members = self.group_members(lead.id);
        if let Some(RecordedTurnEnd::Final {
            turn_id, prompts, ..
        }) = recorded_end(&lead)
        {
            self.bind_recorded_turn_inputs(agent, &turn_id, &prompts);
        }
        let _ = self.complete_pending_final(agent, now_ms);
        let mut uncertain = None;
        let pending = self
            .recover_recorded_steering(&lead, &members, now_ms, |_, member| recorded_end(member));
        if pending && retain_until.is_some_and(|deadline| now_ms < deadline) {
            return true;
        }
        // A later member's transcript lookup can prove earlier inputs too.
        // Resolve all available evidence before declaring any member uncertain.
        for id in &members {
            let reason = self.request_closure_reason(*id, "submission_unconfirmed");
            if let Some(member) = self.requests.get_mut(id).filter(|m| !m.settled()) {
                member.group = None;
                member.phase = RequestPhase::Abandoned;
                member.completed_at_ms = Some(now_ms);
                member.failure_reason = Some(reason.into());
                member.uncertain_outcome = true;
                uncertain =
                    uncertain.or((reason == "submission_unconfirmed").then_some(member.prompt.id));
            }
        }
        if let Some(request) = self.requests.get_mut(&lead.id) {
            request.pending_final = None;
        }
        if let Some(owner) = self.agents.get_mut(&agent) {
            owner.current_request = None;
            owner.actionable_error = uncertain.map(Self::unconfirmed_submission_message);
        }
        true
    }
}
