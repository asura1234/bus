//! Shared developer alert sources: explicit notices and tagged agent messages in every room.
use super::{feishu::AlertSource, AgentId, Author, BusState, Prompt, PromptId, RequestId, RoomId};
use crate::messaging::attention::{
    has_you_mention, plain_action, plain_line, waiting_action, waiting_tag_action,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Eq, Ord, PartialEq, PartialOrd)]
enum Key {
    Prompt(PromptId),
    Final(RequestId),
}

struct Message<'a> {
    source: AlertSource,
    room: RoomId,
    sender: &'a str,
    sender_id: Option<AgentId>,
    text: &'a str,
    directed: bool,
    developer_context: bool,
    at_ms: u64,
}

/// Retained and archived sources share stable IDs. Snapshot repeats, archive moves and
/// coalesced finals cannot replay an alert; the caller's initial snapshot is its baseline.
/// `waiting_only` keeps just `[waiting-on-you]`-tagged hard blockers: Feishu reaches the
/// developer away from the desk, so untagged posts and replies stay in the TUI (sound + dot).
pub(crate) fn new_developer_notifications(
    previous: &BusState,
    next: &BusState,
    waiting_only: bool,
) -> Vec<String> {
    developer_alerts(previous, next, waiting_only)
        .into_iter()
        .map(|alert| alert.line)
        .collect()
}

/// One alert with its durable Bus source and conversation room.
pub(crate) struct DeveloperAlert {
    pub(crate) source: AlertSource,
    pub(crate) room: RoomId,
    pub(crate) sender: Option<AgentId>,
    pub(crate) body: String,
    pub(crate) line: String,
}

pub(crate) fn developer_alerts(
    previous: &BusState,
    next: &BusState,
    waiting_only: bool,
) -> Vec<DeveloperAlert> {
    if !has_potential_alert_changes(previous, next) {
        return Vec::new();
    }
    let known = live_messages(previous);
    let mut next_messages = live_messages(next);
    if !std::sync::Arc::ptr_eq(previous.history(), next.history()) {
        append_newly_archived_messages(previous, next, &mut next_messages);
    }
    let mut added: Vec<_> = next_messages
        .into_iter()
        .filter(|(key, message)| {
            !known.contains_key(key) && !present_in_previous_archive(previous, key, message.room)
        })
        .collect();
    added.sort_by_key(|(_, message)| message.at_ms);
    added
        .into_iter()
        .filter_map(|(_, message)| {
            let sender = plain_line(message.sender);
            // Feishu needs the literal tag: the legacy phrase also matches "nothing is
            // waiting on you", which turned plain status replies into DMs.
            let action = if message.developer_context && !waiting_only {
                waiting_action(message.text)
            } else {
                waiting_tag_action(message.text)
            };
            let (body, line) = if let Some(action) = action {
                let body = plain_action(action);
                let line = format!("{sender} is waiting on you: {body}");
                (body, line)
            } else if !waiting_only && (message.directed || has_you_mention(message.text)) {
                let body = plain_line(message.text.trim_start());
                let body = if body.is_empty() {
                    "Attached files".to_string()
                } else {
                    body
                };
                let line = format!("{sender} to you: {body}");
                (body, line)
            } else {
                return None;
            };
            Some(DeveloperAlert {
                source: message.source,
                room: message.room,
                sender: message.sender_id,
                body,
                line,
            })
        })
        .collect()
}

/// Fast O(live) check: skip building BTreeMaps when no new prompts/notices were
/// allocated, archive did not change, and no live request gained a reply.
fn has_potential_alert_changes(previous: &BusState, next: &BusState) -> bool {
    if !std::sync::Arc::ptr_eq(previous.history(), next.history()) {
        return true;
    }
    if next.next_id != previous.next_id {
        return true;
    }
    if next.rooms.len() != previous.rooms.len() || next.requests.len() != previous.requests.len() {
        return true;
    }
    for (id, room) in &next.rooms {
        match previous.rooms.get(id) {
            Some(prev_room) if prev_room.notices.len() == room.notices.len() => {
                if room.notices.last().map(|p| p.id) != prev_room.notices.last().map(|p| p.id) {
                    return true;
                }
            }
            _ => return true,
        }
    }
    for (id, request) in next.requests.iter() {
        match previous.requests.get(id) {
            Some(prev) => {
                if request.reply().is_some() && prev.reply().is_none() {
                    return true;
                }
                if request.prompt.id != prev.prompt.id {
                    return true;
                }
            }
            None => return true,
        }
    }
    false
}

/// O(delta_archived) inclusion of notices and requests that were created and
/// archived between `previous` and `next` before the observer saw them live.
fn append_newly_archived_messages<'a>(
    previous: &BusState,
    next: &'a BusState,
    result: &mut BTreeMap<Key, Message<'a>>,
) {
    let forwarded: BTreeSet<_> = next
        .reply_routes
        .values()
        .filter_map(|route| route.notification())
        .chain(
            next.worker_events
                .values()
                .filter_map(|event| event.route.notification()),
        )
        .collect();
    for (room, notice) in next
        .history()
        .newly_archived_notices_since(previous.history())
    {
        if next.room(room).is_some() {
            insert_prompt(next, room, notice, result);
        }
    }
    for request in next
        .history()
        .newly_archived_requests_since(previous.history())
    {
        insert_request_messages(next, request, &forwarded, result);
    }
}

fn insert_request_messages<'a>(
    state: &'a BusState,
    request: &'a super::Request,
    forwarded: &BTreeSet<RequestId>,
    result: &mut BTreeMap<Key, Message<'a>>,
) {
    // These prompts quote an already observed reply or room fact, not a new agent send.
    insert_prompt(state, request.room_id, &request.prompt, result);
    if forwarded.contains(&request.id) {
        if let Some(message) = result.get_mut(&Key::Prompt(request.prompt.id)) {
            message.directed = false;
            message.text = "";
        }
    }
    if let Some(reply) = request.reply() {
        let key = Key::Final(request.reply_key());
        let developer_context = request.prompt.author == Author::Developer
            || result
                .get(&key)
                .is_some_and(|message| message.developer_context);
        result.insert(
            key,
            Message {
                source: AlertSource {
                    prompt_id: state
                        .request(request.reply_key())
                        .map_or(request.prompt.id, |source| source.prompt.id),
                    request_id: Some(request.reply_key()),
                },
                room: request.room_id,
                sender: state
                    .agent(request.agent_id)
                    .map_or("Bus", |a| a.name.as_str()),
                sender_id: Some(request.agent_id),
                text: crate::messaging::attention::text(&reply.text).unwrap_or(&reply.text),
                directed: false,
                developer_context,
                at_ms: request.completed_at_ms.unwrap_or(reply.received_at_ms),
            },
        );
    }
}

/// O(log N_archive) check ensuring an archived item already present in `previous`
/// never replays as a new alert if live sets differ.
fn present_in_previous_archive(previous: &BusState, key: &Key, room: RoomId) -> bool {
    match *key {
        Key::Prompt(prompt_id) => {
            previous.has_notice(room, prompt_id) || previous.has_prompt_in_requests(prompt_id)
        }
        Key::Final(request_id) => previous
            .request(request_id)
            .is_some_and(|request| request.reply().is_some()),
    }
}

fn live_messages(state: &BusState) -> BTreeMap<Key, Message<'_>> {
    let mut result = BTreeMap::new();
    for room in state.rooms() {
        for notice in state.live_notices(room.id) {
            insert_prompt(state, room.id, notice, &mut result);
        }
    }
    let forwarded: BTreeSet<_> = state
        .reply_routes
        .values()
        .filter_map(|route| route.notification())
        .chain(
            state
                .worker_events
                .values()
                .filter_map(|event| event.route.notification()),
        )
        .collect();
    for request in state.live_requests() {
        insert_request_messages(state, request, &forwarded, &mut result);
    }
    result
}

fn insert_prompt<'a>(
    state: &'a BusState,
    room: RoomId,
    prompt: &'a Prompt,
    messages: &mut BTreeMap<Key, Message<'a>>,
) {
    if state.stale_dialog_notice(room, prompt) {
        return;
    }
    let (sender, sender_id, directed) = match prompt.author {
        Author::Agent(id) => (
            state.agent(id).map_or("Bus", |a| a.name.as_str()),
            Some(id),
            prompt.recipient_ids.is_empty(),
        ),
        Author::Bus => match &prompt.attention_origin {
            Some(origin) => (origin.agent_name.as_str(), Some(origin.agent_id), false),
            None => return,
        },
        Author::Developer | Author::Bot(_) => return,
    };
    messages.insert(
        Key::Prompt(prompt.id),
        Message {
            source: AlertSource {
                prompt_id: prompt.id,
                request_id: None,
            },
            room,
            sender,
            sender_id,
            text: crate::messaging::attention::text(&prompt.text).unwrap_or(&prompt.text),
            directed,
            developer_context: prompt.recipient_ids.is_empty(),
            at_ms: prompt.submitted_at_ms,
        },
    );
}
