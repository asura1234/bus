//! Decides when a Bus room should ding for a new message, like a group chat.
use crate::messaging::model::{Author, BusState, PromptId, Room, RoomId};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

/// One ding covers a burst of messages arriving within this window.
pub(super) const RING_COOLDOWN: Duration = Duration::from_millis(1500);
/// Snapshots this soon after start or resume replay what happened while Bus was closed.
pub(super) const STARTUP_GRACE: Duration = Duration::from_secs(2);

/// Whether a sound-enabled room gained a message the developer did not write.
#[cfg(test)]
pub(super) fn new_message_should_ring(previous: &BusState, next: &BusState) -> bool {
    ringing_room(previous, next).is_some()
}

/// The first sound-enabled room that gained a message the developer did not
/// write: an agent's final reply, a prompt authored by an agent (`send
/// --as`), or an agent's report to the developer. Every new prompt counts, not
/// only each room's latest, because the developer may send right after an agent
/// within one snapshot interval.
pub(super) fn ringing_room(previous: &BusState, next: &BusState) -> Option<RoomId> {
    if !next.rooms().any(Room::sound_enabled) {
        return None;
    }
    let rings = |room: RoomId| next.room(room).is_some_and(Room::sound_enabled);
    let new_reply = next
        .rooms()
        .filter(|room| room.sound_enabled())
        .find(|room| {
            let before = previous.room(room.id);
            room.latest_replies.iter().any(|(agent, reply)| {
                before
                    .and_then(|before| before.latest_replies.get(agent))
                    .map(|known| known.request_id)
                    != Some(reply.request_id)
            })
        })
        .map(|room| room.id);
    if new_reply.is_some() {
        return new_reply;
    }
    let known: BTreeSet<PromptId> = previous
        .live_requests()
        .map(|request| request.prompt.id)
        .chain(
            previous
                .rooms()
                .filter_map(|room| room.latest_prompt.as_ref().map(|prompt| prompt.id)),
        )
        .chain(
            previous
                .rooms()
                .flat_map(|room| previous.live_notices(room.id).map(|prompt| prompt.id)),
        )
        .collect();
    let is_new_ring = |(room, prompt): &(RoomId, &crate::messaging::model::Prompt)| {
        prompt.author != Author::Developer
            && rings(*room)
            && !known.contains(&prompt.id)
            && !previous.has_notice(*room, prompt.id)
            && !previous.has_prompt_in_requests(prompt.id)
            && !next.stale_dialog_notice(*room, prompt)
    };
    if let Some((room, _)) = next
        .live_requests()
        .map(|request| (request.room_id, &request.prompt))
        .chain(
            next.rooms()
                .filter_map(|room| room.latest_prompt.as_ref().map(|prompt| (room.id, prompt))),
        )
        .chain(next.rooms().flat_map(|room| {
            next.live_notices(room.id)
                .map(move |prompt| (room.id, prompt))
        }))
        .find(is_new_ring)
    {
        return Some(room);
    }
    if !std::sync::Arc::ptr_eq(previous.history(), next.history()) {
        let archived_requests = next
            .history()
            .newly_archived_requests_since(previous.history());
        let archived_notices = next
            .history()
            .newly_archived_notices_since(previous.history());
        return archived_requests
            .into_iter()
            .map(|request| (request.room_id, &request.prompt))
            .chain(archived_notices)
            .find(is_new_ring)
            .map(|(room, _)| room);
    }
    None
}

/// Rate-limits dings: silent during the startup grace, then one per burst.
#[derive(Debug)]
pub(super) struct Ringer {
    started: Instant,
    last: Option<Instant>,
}

impl Ringer {
    pub(super) fn new(started: Instant) -> Self {
        Self {
            started,
            last: None,
        }
    }

    /// Records and allows a ding at `now`, or refuses it.
    pub(super) fn allow(&mut self, now: Instant) -> bool {
        if now.saturating_duration_since(self.started) < STARTUP_GRACE
            || self
                .last
                .is_some_and(|last| now.saturating_duration_since(last) < RING_COOLDOWN)
        {
            return false;
        }
        self.last = Some(now);
        true
    }
}
