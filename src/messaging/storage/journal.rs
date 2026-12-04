//! A small write-ahead journal beside `state.json` for the composer's hot
//! commands.
//!
//! A full save re-reads, serializes and fsyncs the whole state. Once a session
//! holds a long history that costs hundreds of milliseconds in a debug build,
//! and doing it for every draft keystroke and every send made Enter wait on
//! several saves in a row. Draft edits and draft submissions are instead
//! recorded here, durably, before they are acknowledged. `state.json` stores the
//! journal sequence it already contains, so loading replays only newer entries
//! and every full save folds them in.
use serde::{Deserialize, Serialize};

use crate::messaging::model::{
    BusState, Draft, ModelError, PromptId, RequestId, RoomId, SendInterrupt, SendInterruptOutcome,
    SendMode,
};

const JOURNAL_VERSION: u64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CompletionPhase {
    Queued,
    NativeRequested,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum JournalOp {
    DraftText {
        room: RoomId,
        text: String,
    },
    /// Sends the room's draft as it stands at this point in the journal.
    Submit {
        room: RoomId,
        queued: bool,
        now_ms: u64,
    },
    SubmitDraft {
        room: RoomId,
        draft: Draft,
        queued: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<SendMode>,
        now_ms: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<PromptId>,
    },
    SubmitInterruptDraft {
        room: RoomId,
        draft: Draft,
        now_ms: u64,
        interrupts: Vec<(RequestId, SendInterrupt)>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<PromptId>,
    },
    SendInterruptProgress {
        room: RoomId,
        request_id: RequestId,
        claim: bool,
        outcome: SendInterruptOutcome,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        release: Option<SendInterrupt>,
    },
    DeliveryTimestamps {
        room: RoomId,
        request_id: RequestId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        queued_at_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eligible_at_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        native_requested_at_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_delivered_at_ms: Option<u64>,
    },
    /// Equality is the completion guard, not attempt identity: 1005 -> 1005
    /// remains eligible for another completion whose expected start is 1005.
    DeliveryTimestampCompletion {
        room: RoomId,
        request_id: RequestId,
        phase: CompletionPhase,
        started_at_ms: u64,
        completed_at_ms: u64,
    },
}

impl JournalOp {
    pub(crate) fn complete_queued(
        room: RoomId,
        request_id: RequestId,
        started_at_ms: u64,
        completed_at_ms: u64,
    ) -> Self {
        Self::DeliveryTimestampCompletion {
            room,
            request_id,
            phase: CompletionPhase::Queued,
            started_at_ms,
            completed_at_ms,
        }
    }

    fn room(&self) -> RoomId {
        match self {
            Self::DraftText { room, .. }
            | Self::Submit { room, .. }
            | Self::SubmitDraft { room, .. }
            | Self::SubmitInterruptDraft { room, .. }
            | Self::SendInterruptProgress { room, .. }
            | Self::DeliveryTimestamps { room, .. }
            | Self::DeliveryTimestampCompletion { room, .. } => *room,
        }
    }

    pub(crate) fn apply(&self, state: &mut BusState) -> Result<(), ModelError> {
        match self {
            Self::DraftText { room, text } => state.set_draft_text(*room, text),
            Self::Submit {
                room,
                queued: true,
                now_ms,
            } => state.submit_draft_queued(*room, *now_ms).map(drop),
            Self::Submit {
                room,
                queued: false,
                now_ms,
            } => state.submit_draft(*room, *now_ms).map(drop),
            Self::SubmitDraft {
                room,
                draft,
                queued,
                mode,
                now_ms,
                reply_to,
            } => {
                if let Some(mode) = mode {
                    return state
                        .submit_draft_with_mode(*room, draft.clone(), *now_ms, *mode, *reply_to)
                        .map(drop);
                }
                let requests =
                    state.submit_draft_exact(*room, draft.clone(), *now_ms, *queued, *reply_to)?;
                if *queued {
                    state.record_send_mode(&requests, SendMode::Queue)?;
                }
                Ok(())
            }
            Self::SubmitInterruptDraft {
                room,
                draft,
                now_ms,
                interrupts,
                reply_to,
            } => {
                let requests =
                    state.submit_draft_exact(*room, draft.clone(), *now_ms, true, *reply_to)?;
                state.record_send_mode(&requests, SendMode::Interrupt)?;
                for id in &requests {
                    state.mark_interrupt_delivery(*id)?;
                }
                for (id, interrupt) in interrupts {
                    if requests.contains(id) {
                        state.stage_send_interrupt(*id, interrupt.clone())?;
                    }
                }
                Ok(())
            }
            Self::SendInterruptProgress {
                request_id,
                claim,
                outcome,
                release,
                ..
            } => {
                state.record_send_interrupt_progress(*request_id, *claim, outcome.clone())?;
                if let Some(intent) = release {
                    let recipient = state
                        .request(*request_id)
                        .ok_or(ModelError::UnknownRequest(*request_id))?
                        .agent_id;
                    state.release_send_interrupt_claim(recipient, intent);
                }
                Ok(())
            }
            Self::DeliveryTimestampCompletion {
                request_id,
                phase,
                started_at_ms,
                completed_at_ms,
                ..
            } => match phase {
                CompletionPhase::Queued => {
                    state.finish_queued(*request_id, *started_at_ms, *completed_at_ms)
                }
                CompletionPhase::NativeRequested => {
                    state.finish_native_requested(*request_id, *started_at_ms, *completed_at_ms)
                }
            },
            Self::DeliveryTimestamps {
                request_id,
                queued_at_ms,
                eligible_at_ms,
                native_requested_at_ms,
                reply_delivered_at_ms,
                ..
            } => {
                if let Some(at_ms) = eligible_at_ms {
                    state.record_eligible(*request_id, *at_ms);
                }
                if let Some(at_ms) = queued_at_ms {
                    state.record_queued(*request_id, *at_ms)?;
                }
                if let Some(at_ms) = native_requested_at_ms {
                    state.record_native_requested(*request_id, *at_ms)?;
                }
                if let Some(at_ms) = reply_delivered_at_ms {
                    state.record_reply_delivered(*request_id, *at_ms);
                }
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct JournalEntry {
    pub(super) seq: u64,
    pub(super) op: JournalOp,
}

#[derive(Serialize, Deserialize)]
pub(super) struct JournalDocument {
    pub(super) version: u64,
    pub(super) entries: Vec<JournalEntry>,
}

impl JournalDocument {
    pub(super) fn new(entries: Vec<JournalEntry>) -> Self {
        Self {
            version: JOURNAL_VERSION,
            entries,
        }
    }

    pub(super) fn supported(&self) -> bool {
        self.version == JOURNAL_VERSION
    }
}

/// Keeps only the newest draft per room since that room's last submission:
/// an older draft can never be the one a later replay sends.
pub(super) fn push_coalesced(entries: &mut Vec<JournalEntry>, entry: JournalEntry) {
    if let JournalOp::DraftText { room, .. } = &entry.op {
        let previous = entries.iter().rposition(|old| old.op.room() == *room);
        if let Some(index) =
            previous.filter(|&index| matches!(entries[index].op, JournalOp::DraftText { .. }))
        {
            entries.remove(index);
        }
    }
    entries.push(entry);
}

/// Replays entries newer than `base_seq` onto the state they were recorded
/// after. An entry the state no longer accepts (its room was deleted by a later
/// full save) cannot be newer than that save, so it is skipped, not fatal.
pub(super) fn replay(state: &mut BusState, entries: &[JournalEntry], base_seq: u64) {
    for entry in entries.iter().filter(|entry| entry.seq > base_seq) {
        if let Err(error) = entry.op.apply(state) {
            tracing::warn!(
                event = "bus.storage.journal_skipped",
                seq = entry.seq,
                %error,
                "Journal entry no longer applies"
            );
        }
    }
}
