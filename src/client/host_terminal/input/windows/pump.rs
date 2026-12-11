//! Bracketed paste and physical Escape framing into client input events.
use super::super::windows_client_input_event_from_raw;
use super::records::PlatformInputItem;

pub(super) struct WindowsInputPump {
    framer: crate::protocol::keys::host::RawInputFramer,
    paste_from_win32_key_records: bool,
    pending_physical_escape: Option<(
        crate::protocol::wire::ClientInputEvent,
        bool,
        std::time::Instant,
    )>,
    pending_raw_read_at: Option<std::time::Instant>,
}

impl Default for WindowsInputPump {
    fn default() -> Self {
        Self {
            framer: crate::protocol::keys::host::RawInputFramer::for_host_input(),
            paste_from_win32_key_records: false,
            pending_physical_escape: None,
            pending_raw_read_at: None,
        }
    }
}

impl WindowsInputPump {
    #[cfg(test)]
    pub(super) fn process(
        &mut self,
        item: PlatformInputItem,
    ) -> Vec<crate::protocol::wire::ClientInputEvent> {
        self.process_at(item, std::time::Instant::now()).0
    }

    pub(super) fn process_at(
        &mut self,
        item: PlatformInputItem,
        read_at: std::time::Instant,
    ) -> (
        Vec<crate::protocol::wire::ClientInputEvent>,
        std::time::Instant,
    ) {
        let mut events = Vec::new();
        let mut batch_read_at = read_at;
        if let Some((escape, open_bracket, esc_read_at)) = self.pending_physical_escape.take() {
            let raw_bytes = item.raw_bytes();
            let continues_sgr = if open_bracket {
                raw_bytes.is_some_and(|bytes| bytes.starts_with(b"<"))
            } else {
                raw_bytes.is_some_and(|bytes| bytes.starts_with(b"[<"))
            };
            if continues_sgr {
                let prefix: &[u8] = if open_bracket { b"\x1b[" } else { b"\x1b" };
                let raw_events = self.framer.push(prefix);
                events.extend(self.process_raw_events(raw_events));
                self.note_framer_read_at(esc_read_at);
                batch_read_at = batch_read_at.min(esc_read_at);
            } else if !open_bracket && raw_bytes == Some(b"[") {
                self.pending_physical_escape = Some((escape, true, esc_read_at));
                return (events, esc_read_at);
            } else {
                events.push(escape);
                batch_read_at = batch_read_at.min(esc_read_at);
                if open_bracket {
                    let raw_events = self.framer.push(b"[");
                    events.extend(self.process_raw_events(raw_events));
                    self.note_framer_read_at(esc_read_at);
                }
            }
        }
        if let Some(escape) = item.physical_escape_press() {
            if !self.framer.has_pending_bracketed_paste() {
                if let Some(prev) = self.pending_raw_read_at.take() {
                    batch_read_at = batch_read_at.min(prev);
                }
                let raw_events = self.framer.flush_timeout();
                events.extend(self.process_raw_events(raw_events));
                self.pending_physical_escape = Some((escape, false, read_at));
                return (events, batch_read_at);
            }
        }

        let prev_raw = self.pending_raw_read_at;
        let mut next = match item {
            PlatformInputItem::Bytes(bytes) => {
                let raw_events = self.framer.push(&bytes);
                self.process_raw_events(raw_events)
            }
            PlatformInputItem::Semantic(event) => {
                let raw_events = self.framer.flush_timeout();
                let mut events = self.process_raw_events(raw_events);
                events.push(event);
                events
            }
            PlatformInputItem::PasteAwareBytes {
                paste_bytes,
                raw_bytes,
                win32_paste_bytes,
            } => {
                let pending_paste = self.framer.has_pending_bracketed_paste();
                let decode_win32_record = self.paste_from_win32_key_records || !pending_paste;
                let raw_events = if decode_win32_record {
                    if pending_paste {
                        self.framer.push(&win32_paste_bytes)
                    } else {
                        self.framer.push(&raw_bytes)
                    }
                } else {
                    self.framer.push(&paste_bytes)
                };
                if decode_win32_record && self.framer.has_pending_bracketed_paste() {
                    self.paste_from_win32_key_records = true;
                }
                self.process_raw_events(raw_events)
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
                    let raw_events = self.framer.push(bytes);
                    self.process_raw_events(raw_events)
                } else {
                    let raw_events = self.framer.flush_timeout();
                    let mut output = self.process_raw_events(raw_events);
                    output.extend(events);
                    output
                }
            }
        };
        if !next.is_empty() {
            if let Some(prev) = prev_raw {
                batch_read_at = batch_read_at.min(prev);
            }
        }
        self.note_framer_read_at(read_at);
        events.append(&mut next);
        (events, batch_read_at)
    }

    #[cfg(test)]
    pub(super) fn idle(&mut self) -> Vec<crate::protocol::wire::ClientInputEvent> {
        self.idle_at(std::time::Instant::now()).0
    }

    pub(super) fn idle_at(
        &mut self,
        now: std::time::Instant,
    ) -> (
        Vec<crate::protocol::wire::ClientInputEvent>,
        std::time::Instant,
    ) {
        let mut events = Vec::new();
        let mut batch_read_at = now;
        if let Some((escape, open_bracket, esc_read_at)) = self.pending_physical_escape.take() {
            events.push(escape);
            batch_read_at = batch_read_at.min(esc_read_at);
            if open_bracket {
                let raw_events = self.framer.push(b"[");
                events.extend(self.process_raw_events(raw_events));
                self.note_framer_read_at(esc_read_at);
            }
        }
        if let Some(prev) = self.pending_raw_read_at.take() {
            batch_read_at = batch_read_at.min(prev);
        }
        let raw_events = self.framer.flush_timeout();
        events.extend(self.process_raw_events(raw_events));
        if self.framer.has_pending_input() {
            self.pending_raw_read_at = Some(batch_read_at);
        }
        (events, batch_read_at)
    }

    fn note_framer_read_at(&mut self, read_at: std::time::Instant) {
        if self.framer.has_pending_input() {
            self.pending_raw_read_at = Some(
                self.pending_raw_read_at
                    .map_or(read_at, |prev| prev.min(read_at)),
            );
        } else {
            self.pending_raw_read_at = None;
        }
    }

    fn process_raw_events(
        &mut self,
        mut events: Vec<crate::protocol::keys::host::RawInputEvent>,
    ) -> Vec<crate::protocol::wire::ClientInputEvent> {
        for event in &mut events {
            if let crate::protocol::keys::host::RawInputEvent::Paste(text) = event {
                decode_windows_terminal_paste_enters(text);
                self.paste_from_win32_key_records = false;
            }
        }
        Self::raw_events_to_client_events(events)
    }

    fn raw_events_to_client_events(
        events: Vec<crate::protocol::keys::host::RawInputEvent>,
    ) -> Vec<crate::protocol::wire::ClientInputEvent> {
        events
            .into_iter()
            .filter_map(windows_client_input_event_from_raw)
            .collect()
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
