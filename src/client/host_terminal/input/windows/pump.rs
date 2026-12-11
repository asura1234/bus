//! Bracketed paste and physical Escape framing into client input events.
use super::super::windows_client_input_event_from_raw;
use super::records::PlatformInputItem;
use std::time::Instant;

pub(super) struct WindowsInputPump {
    framer: crate::protocol::keys::host::RawInputFramer,
    paste_from_win32_key_records: bool,
    pending_physical_escape: Option<(crate::protocol::wire::ClientInputEvent, bool, Instant)>,
}

impl Default for WindowsInputPump {
    fn default() -> Self {
        Self {
            framer: crate::protocol::keys::host::RawInputFramer::for_host_input(),
            paste_from_win32_key_records: false,
            pending_physical_escape: None,
        }
    }
}

impl WindowsInputPump {
    #[cfg(test)]
    pub(super) fn process(
        &mut self,
        item: PlatformInputItem,
    ) -> Vec<crate::protocol::wire::ClientInputEvent> {
        self.process_stamped(item, Instant::now())
            .into_iter()
            .flat_map(|(events, _)| events)
            .collect()
    }

    pub(super) fn process_stamped(
        &mut self,
        item: PlatformInputItem,
        read_at: Instant,
    ) -> Vec<(Vec<crate::protocol::wire::ClientInputEvent>, Instant)> {
        let mut batches = Vec::new();
        if let Some((escape, open_bracket, esc_read_at)) = self.pending_physical_escape.take() {
            let raw_bytes = item.raw_bytes();
            let continues_sgr = if open_bracket {
                raw_bytes.is_some_and(|bytes| bytes.starts_with(b"<"))
            } else {
                raw_bytes.is_some_and(|bytes| bytes.starts_with(b"[<"))
            };
            if continues_sgr {
                let prefix: &[u8] = if open_bracket { b"\x1b[" } else { b"\x1b" };
                self.push_framer_bytes(prefix, esc_read_at, &mut batches);
            } else if !open_bracket && raw_bytes == Some(b"[") {
                self.pending_physical_escape = Some((escape, true, esc_read_at));
                return batches;
            } else {
                batches.push((vec![escape], esc_read_at));
                if open_bracket {
                    self.push_framer_bytes(b"[", esc_read_at, &mut batches);
                }
            }
        }
        if let Some(escape) = item.physical_escape_press() {
            if !self.framer.has_pending_bracketed_paste() {
                self.flush_framer_into(&mut batches);
                self.pending_physical_escape = Some((escape, false, read_at));
                return batches;
            }
        }

        match item {
            PlatformInputItem::Bytes(bytes) => {
                self.push_framer_bytes(&bytes, read_at, &mut batches);
            }
            PlatformInputItem::Semantic(event) => {
                self.flush_framer_into(&mut batches);
                batches.push((vec![event], read_at));
            }
            PlatformInputItem::PasteAwareBytes {
                paste_bytes,
                raw_bytes,
                win32_paste_bytes,
            } => {
                let pending_paste = self.framer.has_pending_bracketed_paste();
                let decode_win32_record = self.paste_from_win32_key_records || !pending_paste;
                let bytes = if decode_win32_record {
                    if pending_paste {
                        &win32_paste_bytes
                    } else {
                        &raw_bytes
                    }
                } else {
                    &paste_bytes
                };
                self.push_framer_bytes(bytes, read_at, &mut batches);
                if decode_win32_record && self.framer.has_pending_bracketed_paste() {
                    self.paste_from_win32_key_records = true;
                }
            }
            PlatformInputItem::PasteAwareKey {
                bytes,
                win32_paste_bytes,
                events,
            } => {
                if self.framer.has_pending_bracketed_paste() {
                    let bytes = if self.paste_from_win32_key_records {
                        &win32_paste_bytes
                    } else {
                        &bytes
                    };
                    self.push_framer_bytes(bytes, read_at, &mut batches);
                } else {
                    self.flush_framer_into(&mut batches);
                    if !events.is_empty() {
                        batches.push((events, read_at));
                    }
                }
            }
        }
        batches
    }

    #[cfg(test)]
    pub(super) fn idle(&mut self) -> Vec<crate::protocol::wire::ClientInputEvent> {
        self.idle_stamped()
            .into_iter()
            .flat_map(|(events, _)| events)
            .collect()
    }

    pub(super) fn idle_stamped(
        &mut self,
    ) -> Vec<(Vec<crate::protocol::wire::ClientInputEvent>, Instant)> {
        let mut batches = Vec::new();
        if let Some((escape, open_bracket, esc_read_at)) = self.pending_physical_escape.take() {
            batches.push((vec![escape], esc_read_at));
            if open_bracket {
                self.push_framer_bytes(b"[", esc_read_at, &mut batches);
            }
        }
        self.flush_framer_into(&mut batches);
        batches
    }

    fn push_framer_bytes(
        &mut self,
        bytes: &[u8],
        read_at: Instant,
        batches: &mut Vec<(Vec<crate::protocol::wire::ClientInputEvent>, Instant)>,
    ) {
        let stamped = self.framer.push_stamped(bytes, read_at);
        self.push_stamped_raw_events(stamped, batches);
    }

    fn flush_framer_into(
        &mut self,
        batches: &mut Vec<(Vec<crate::protocol::wire::ClientInputEvent>, Instant)>,
    ) {
        let stamped = self.framer.flush_timeout_stamped();
        self.push_stamped_raw_events(stamped, batches);
    }

    fn push_stamped_raw_events(
        &mut self,
        stamped: Vec<(crate::protocol::keys::host::RawInputEvent, Instant)>,
        batches: &mut Vec<(Vec<crate::protocol::wire::ClientInputEvent>, Instant)>,
    ) {
        for (mut event, ts) in stamped {
            if let crate::protocol::keys::host::RawInputEvent::Paste(text) = &mut event {
                decode_windows_terminal_paste_enters(text);
                self.paste_from_win32_key_records = false;
            }
            if let Some(client_event) = windows_client_input_event_from_raw(event) {
                batches.push((vec![client_event], ts));
            }
        }
    }
}

impl PlatformInputItem {
    fn raw_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes)
            | Self::PasteAwareBytes {
                raw_bytes: bytes, ..
            } => Some(bytes),
            Self::Semantic(_) | Self::PasteAwareKey { .. } => None,
        }
    }

    fn physical_escape_press(&self) -> Option<crate::protocol::wire::ClientInputEvent> {
        let event = match self {
            Self::Semantic(event) => event,
            Self::PasteAwareKey { events, .. } if events.len() == 1 => &events[0],
            _ => return None,
        };
        matches!(
            event,
            crate::protocol::wire::ClientInputEvent::Key {
                code: crate::protocol::wire::ClientKeyCode::Esc,
                modifiers: 0,
                kind: crate::protocol::wire::ClientKeyKind::Press,
                repeat_count: 1,
                source: crate::protocol::wire::ClientKeySource::WindowsConsole { record },
                ..
            } if record.virtual_scan_code != 0
        )
        .then(|| event.clone())
    }
}

fn decode_windows_terminal_paste_enters(text: &mut String) {
    const ENTER_REPORT_PAIR: &str = "\x1b[13;28;13;1;0;1_\x1b[13;28;13;0;0;1_";

    // Windows Terminal can encode pasted newlines as an adjacent unmodified
    // Enter press/release pair. Keep every other report-shaped payload opaque.
    if text.contains(ENTER_REPORT_PAIR) {
        *text = text.replace(ENTER_REPORT_PAIR, "\r");
    }
}
