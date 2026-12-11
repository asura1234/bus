//! Quit confirmation timing and retry state.
use super::{storage_paused, BusUi, Effect};
use std::time::Instant;

fn quit_save_timeout() -> std::time::Duration {
    // Tests set a short window so the second Ctrl+Q can confirm a force quit
    // without waiting out the production 5s save.
    std::env::var("BUS_QUIT_SAVE_TIMEOUT_MS")
        .ok()
        .and_then(|text| text.parse::<u64>().ok())
        .map(std::time::Duration::from_millis)
        .unwrap_or(std::time::Duration::from_secs(5))
}
const QUIT_FORCE_WINDOW: std::time::Duration = std::time::Duration::from_secs(5);

impl BusUi {
    pub(super) fn request_quit(&mut self) {
        // Repeated presses while saving must not postpone the warning.
        if self.quitting.is_some() {
            return;
        }
        tracing::info!(
            event = "bus.quit.requested",
            pending_count = self.pending.len(),
            failed_count = self.failed.len(),
            last_command_id = self.snapshot.last_command_id,
            "Save and quit requested"
        );
        self.force_exit_until = None;
        self.quitting = Some(std::time::Instant::now());
        self.flush_all_drafts();
        let failed = std::mem::take(&mut self.failed);
        for pending in failed {
            match pending.effect {
                Effect::Text(room, _) => self.queue_draft_text_now(room),
                Effect::Recipients(room, _) => self.recipients_changed(room),
                _ => {
                    self.queue(pending.command, pending.effect);
                }
            }
        }
    }

    pub(super) fn tick_quit(&mut self, now: Instant) -> bool {
        let mut changed = false;
        if self.force_exit_until.is_some_and(|until| now >= until) {
            self.force_exit_until = None;
            changed = true;
        }
        if let Some(started) = self
            .quitting
            .filter(|started| {
                now.duration_since(*started) > quit_save_timeout() || !self.failed.is_empty()
            })
            .filter(|_| !self.exit_ready)
        {
            let pending = self.pending.front();
            let failed = self.failed.first();
            tracing::warn!(
                event = "bus.quit.warning",
                reason = if self.failed.is_empty() { "save_timeout" } else { "failed_command" },
                elapsed_ms = now.duration_since(started).as_millis() as u64,
                pending_count = self.pending.len(),
                failed_count = self.failed.len(),
                pending_command_id = ?pending.map(|pending| pending.id),
                pending_command = ?pending.map(|pending| crate::messaging::perf::command_name(&pending.command)),
                pending_enqueued = pending.is_some_and(|pending| pending.enqueued),
                pending_result = match pending.and_then(|pending| pending.result.as_ref()) {
                    None => "waiting",
                    Some(Ok(())) => "ok",
                    Some(Err(_)) => "error",
                },
                pending_snapshot_ack = pending.is_some_and(|pending| self.snapshot.last_command_id >= pending.id),
                failed_command_id = ?failed.map(|pending| pending.id),
                failed_command = ?failed.map(|pending| crate::messaging::perf::command_name(&pending.command)),
                storage_paused = self.failed.iter().chain(self.pending.iter()).any(storage_paused),
                last_command_id = self.snapshot.last_command_id,
                snapshot_error_present = self.snapshot.error.is_some(),
                "Quit waiting for saves; force-exit confirmation available for 5s"
            );
            self.quitting = None;
            self.force_exit_until = Some(now + QUIT_FORCE_WINDOW);
            changed = true;
        }
        changed
    }
}
