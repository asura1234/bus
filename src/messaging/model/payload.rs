//! Native delivery text and its exact callback-matching payload.
use super::{AgentId, Author, BusState, Provider, Request, RequestId, RoomId};

impl BusState {
    pub(super) fn message_sender(&self, author: &Author) -> Option<(String, RoomId)> {
        let Author::Agent(id) = author else {
            return None;
        };
        self.agent(*id)
            .map(|agent| (agent.name.clone(), agent.room_id))
            .or_else(|| {
                self.retired_agent(*id)
                    .map(|agent| (agent.name.clone(), agent.room))
            })
    }

    /// Identity in messages; history's separate label retains its deleted marker.
    pub(crate) fn agent_message_label(&self, id: AgentId) -> String {
        self.agent(id)
            .map(|agent| agent.name.as_str())
            .or_else(|| self.retired_agent(id).map(|agent| agent.name.as_str()))
            .map_or_else(
                || format!("agent {}", id.0),
                |name| self.named_agent_label(id, name),
            )
    }

    fn named_agent_label(&self, id: AgentId, name: &str) -> String {
        if name.parse::<u64>().is_ok()
            || self.agent(id).is_none_or(|agent| agent.name != name)
            || self
                .agents()
                .any(|agent| agent.id != id && agent.name == name)
        {
            format!("{name} (agent {})", id.0)
        } else {
            name.to_owned()
        }
    }

    /// Shell-safe selector for actionable commands embedded in a notice.
    pub(crate) fn agent_cli_selector(&self, id: AgentId) -> String {
        let Some(agent) = self.agent(id) else {
            return id.0.to_string();
        };
        if agent.name.parse::<u64>().is_ok() || agent.name.starts_with('-') {
            return id.0.to_string();
        }
        format!("'{}'", agent.name.replace('\'', "'\\''"))
    }

    pub(crate) fn prepare_returned_payload(
        &mut self,
        request: RequestId,
        text: String,
    ) -> (
        String,
        Option<crate::protocol::api::schema::AbortedPayloadAction>,
    ) {
        use crate::protocol::api::{
            schema::AbortedPayloadAction, submission::with_returned_payload,
        };
        let Some(row) = self.requests.get(&request) else {
            return (text, None);
        };
        let Some(aborted) = self
            .agent(row.agent_id)
            .and_then(|agent| agent.autonomous_stop.aborted_payload.as_ref())
        else {
            return (text, None);
        };
        let replay = aborted.replay_when_returned
            && self
                .requests
                .get(&aborted.request_id)
                .is_some_and(|old| old.group == Some(request));
        let cleared = aborted.cleared;
        let payload = aborted.payload.clone();
        if !replay {
            return (
                text,
                (!cleared).then_some(AbortedPayloadAction::Discard(payload)),
            );
        }

        let alternative = with_returned_payload(&payload, &text);
        let row = self
            .requests
            .get_mut(&request)
            .expect("current delivery request");
        if cleared {
            row.submitted_payload = Some(alternative.clone());
            (alternative, None)
        } else {
            row.returned_payload_alternative = Some(alternative);
            (text, Some(AbortedPayloadAction::Replay { replay: payload }))
        }
    }

    pub(crate) fn choose_submitted_payload(&mut self, request: RequestId, replayed: bool) {
        if let Some(row) = self.requests.get_mut(&request) {
            let alternative = row.returned_payload_alternative.take();
            if let Some(alternative) = alternative.filter(|_| replayed) {
                row.submitted_payload = Some(alternative);
            }
        }
    }

    /// Freeze attribution with the rendered text so typing, retries and callback
    /// matching agree, including after a rename or a coordinator restart.
    pub(crate) fn render_request_payload(&mut self, id: RequestId) -> Option<String> {
        let (mut text, message_id, author) = {
            let request = self.requests.get(&id)?;
            if let Some(text) = &request.submitted_payload {
                return Some(text.clone());
            }
            if request.restart_continuation {
                let text = self.restart_continuation_notice(id)?;
                self.requests.get_mut(&id)?.submitted_payload = Some(text.clone());
                return Some(text);
            }
            (
                request.prompt.rendered_payload(),
                request.prompt.id.0,
                request.prompt.author.clone(),
            )
        };
        // Header suppression follows the notice kind. Bus-signed notices and
        // agent-signed outcome-only notices (No reply/abandoned, retired idle)
        // need no reply. Deliverable messages keep only a short header; the
        // reply form lives in the agent system prompt and `bus send --help`.
        let outcome_only = self.outcome_only_notice(id);
        if author != Author::Bus && !outcome_only {
            let request = self.requests.get(&id)?;
            let recipients = if request.prompt.recipient_ids.len() > 1 {
                let names = request
                    .prompt
                    .recipient_ids
                    .iter()
                    .map(|id| self.agent_label(*id))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!(" to {names}")
            } else {
                String::new()
            };
            if let Author::Agent(sender) = request.prompt.author {
                let identity = request
                    .sender_identity
                    .clone()
                    .or_else(|| self.message_sender(&request.prompt.author));
                let (header, from, replace_identity) = if let Some((name, room)) = identity {
                    let label = self.named_agent_label(sender, &name);
                    // The chat attribution never names a room. The delivered
                    // prefix below still names the sender's home room for
                    // every recipient.
                    let header = format!("{label}:");
                    let from = format!("{label} (room {})", room.0);
                    (
                        header,
                        from,
                        starts_with_sender(&text, &name, sender.0, room.0),
                    )
                } else {
                    // Older saves can omit the snapshot after an author is gone.
                    // Its stable ID is known; use the request room without inventing a home room.
                    let label = self.agent_message_label(sender);
                    let header = format!("{label}:");
                    let first = text.lines().next().unwrap_or_default().trim();
                    let name = format!("agent {}", sender.0);
                    let replace = first.eq_ignore_ascii_case(&header)
                        || identity_only_line(first, &name, sender.0);
                    (
                        header,
                        format!("{label} (room {})", request.room_id.0),
                        replace,
                    )
                };
                let marker = format!("[Bus message {message_id} from {from}{recipients}]");
                text = named_payload(&text, &header, &marker, replace_identity);
            } else if let Author::Bot(name) = &author {
                let header = format!("{name}:");
                let marker = format!(
                    "[Bus message {message_id} from {name} (room {}){recipients}]",
                    request.room_id.0
                );
                let replace_identity = text.lines().next().unwrap_or_default().trim() == header;
                text = named_payload(&text, &header, &marker, replace_identity);
            } else {
                let reply = request
                    .prompt
                    .reply_to_message_id
                    .map_or_else(String::new, |source| format!(" replying to {}", source.0));
                let marker = format!(
                    "[Bus message {message_id} from you (room {}){recipients}{reply}]",
                    request.room_id.0
                );
                text = if text.is_empty() {
                    marker
                } else {
                    format!("{marker}\n{text}")
                };
            }
        }
        self.requests.get_mut(&id)?.submitted_payload = Some(text.clone());
        Some(text)
    }
}

impl Request {
    pub(crate) fn matches_callback_payload(&self, payload: &str, provider: Provider) -> bool {
        match &self.submitted_payload {
            Some(typed) => {
                payload_matches_for_provider(payload, typed, provider)
                    || self
                        .returned_payload_alternative
                        .as_deref()
                        .is_some_and(|alternative| {
                            payload_matches_for_provider(payload, alternative, provider)
                        })
            }
            None => {
                payload_matches_for_provider(payload, &self.prompt.rendered_payload(), provider)
            }
        }
    }
}

fn named_payload(text: &str, header: &str, marker: &str, replace_identity: bool) -> String {
    let body = if replace_identity {
        text.split_once('\n').map_or("", |(_, body)| body)
    } else {
        text
    };
    if body.is_empty() {
        format!("{header}\n{marker}")
    } else {
        format!("{header}\n{marker}\n{body}")
    }
}

/// Only an exact identity-only line can be replaced. Forged IDs/rooms and
/// ordinary sentences keep their content and receive the genuine attribution.
fn starts_with_sender(text: &str, name: &str, id: u64, room: u64) -> bool {
    let first = text.lines().next().unwrap_or_default().trim();
    [
        format!("{name} (agent {id}, room {room}):"),
        format!("{name} (agent {id}) (room {room}):"),
        format!("{name} (room {room}):"),
    ]
    .contains(&first.to_owned())
        || identity_only_line(first, name, id)
}

fn identity_only_line(first: &str, name: &str, id: u64) -> bool {
    [
        format!("{name} (agent {id}):"),
        format!("{name} (agent {id})."),
    ]
    .contains(&first.to_owned())
        || [name.to_owned(), format!("agent {id}")]
            .iter()
            .any(|identity| {
                [":", " here —"]
                    .iter()
                    .any(|ending| first.eq_ignore_ascii_case(&format!("{identity}{ending}")))
            })
}

/// Whether a provider's submit hook reports the prompt Bus typed as `typed`:
/// the typed text itself, or image chips with the remaining text. Claude drops
/// blank lines while lifting images; Codex's separate text paste preserves them.
#[cfg(test)]
pub(super) fn payload_matches(payload: &str, typed: &str) -> bool {
    payload_matches_for_provider(payload, typed, Provider::ClaudeCode)
}

pub(super) fn payload_matches_for_provider(payload: &str, typed: &str, provider: Provider) -> bool {
    use crate::agents::providers::claude_code::hooks::{
        claude_lifted_images, claude_text_after_image_reads, claude_text_matches,
        image_placeholder_prefixes, lifted_images, text_after_image_reads,
    };
    let payload = normalized_payload(payload);
    let typed = normalized_payload(typed);
    if payload == typed {
        return true;
    }
    let claude = provider.uses_claude_harness();
    let (liftable, remaining) = if claude {
        claude_lifted_images(&typed)
    } else {
        lifted_images(&typed, false)
    };
    let remaining = remaining.trim_end_matches(|character: char| character.is_ascii_whitespace());
    let prefixes = image_placeholder_prefixes(&payload, claude);
    let matches_lifted = |(length, images)| {
        let text = if claude {
            claude_text_after_image_reads(images, &payload[length..], &typed)
        } else {
            text_after_image_reads(images, &payload[length..], &typed, false)
        };
        text.is_some_and(|text| {
            let text = text.trim_end_matches(|c: char| c.is_ascii_whitespace());
            if claude {
                claude_text_matches(text, remaining)
            } else {
                text == remaining
            }
        })
    };
    let image_match = if claude {
        // The unwrapped body can start with a literal image marker. Verify the
        // boundary against the submitted text and image paths.
        prefixes.take(liftable).any(matches_lifted)
    } else {
        prefixes.last().is_some_and(matches_lifted)
    };
    if image_match {
        return true;
    }
    let (expected_images, expected_text) =
        crate::agents::providers::codex::hooks::image_paste_parts(&typed);
    !expected_images.is_empty()
        && crate::agents::providers::codex::hooks::text_after_image_pastes(
            &payload,
            &expected_images,
            "[Image #",
        )
        .is_some_and(|text| text == normalized_payload(&expected_text))
}

fn normalized_payload(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim_end_matches(|character: char| character.is_ascii_whitespace())
        .to_owned()
}
