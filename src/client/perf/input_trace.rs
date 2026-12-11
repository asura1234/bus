//! End-to-end keystroke-to-render tracing, causal attribution, and live p95 tracking.
//!
//! Zero heap allocation on the normal fast path: every input stage only touches
//! atomic timers and an inline histogram. Only when `e2e_ms >= 50 ms` (rate-limited
//! to at most 5/s) does it construct and enqueue a structured `slow_input` JSONL record.

use crate::utils::perf::histogram::{percentile_ms, AtomicHistogram};
use crate::utils::perf::{append_event, context, last_watchdog_lag_ms, now_us, Timer};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// Input wait in `event_rx` from `stdin` read until event-loop pickup.
pub(crate) static INPUT_QUEUE: Timer = Timer::new("client.input.queue_ms");
/// Parsing and applying input to composer / UI state.
pub(crate) static INPUT_HANDLE: Timer = Timer::new("client.input.handle_ms");
/// Composing the next frame after input handling.
pub(crate) static INPUT_COMPOSE: Timer = Timer::new("client.input.compose_ms");
/// Enqueueing the composed frame to the `host-output` thread.
pub(crate) static INPUT_PRESENT: Timer = Timer::new("client.input.present_ms");
/// Time from `present_queued` until `stdout.flush()` finishes on `host-output`.
pub(crate) static INPUT_OUTPUT: Timer = Timer::new("client.input.output_ms");
/// Hero metric: `stdout.flush()` done minus oldest coalesced `stdin` read timestamp.
pub(crate) static INPUT_E2E: Timer = Timer::new("client.input.e2e_ms");

/// Serializes unit tests that drain the global `INPUT_*` static timers.
#[cfg(test)]
pub(in crate::client) static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Threshold above which a structured `slow_input` record is emitted to `perf/client.jsonl`.
pub(crate) const SLOW_INPUT_THRESHOLD_MS: f64 = 50.0;
/// Rate limit for `slow_input` JSONL records (at most 5 per second -> 200 ms spacing).
const SLOW_INPUT_MIN_INTERVAL_US: u64 = 200_000;
/// Lookback window for matching a recently finished slow `UI_LOOP` iteration.
const RECENT_UI_STALL_WINDOW: Duration = Duration::from_secs(2);

static LAST_SLOW_INPUT_US: AtomicU64 = AtomicU64::new(0);
/// Dedicated live histogram for the Performance Overlay (`KEY p95`), drained once per overlay tick.
static OVERLAY_KEY_HIST: AtomicHistogram = AtomicHistogram::new();
static OVERLAY_KEY_MAX_US: AtomicU64 = AtomicU64::new(0);

/// Per-frame keystroke trace carried from the client event loop through `TerminalOutput`
/// until `stdout.flush()` finishes on `host-output`.
///
/// When multiple frames coalesce in the output queue before one paint, [`Self::coalesce`]
/// preserves the **oldest** `read_at` timestamp so coalesced typing lag is never hidden.
#[derive(Clone, Copy, Debug)]
pub(in crate::client) struct InputTrace {
    pub(in crate::client) read_at: Instant,
    pub(in crate::client) queue_us: u64,
    pub(in crate::client) handle_us: u64,
    pub(in crate::client) compose_us: u64,
    pub(in crate::client) present_us: u64,
    /// True when composition was deferred specifically because `host-output` was busy
    /// (terminal backpressure), as opposed to waiting on a pane snapshot while output was idle.
    pub(in crate::client) deferred_by_output_busy: bool,
    /// Anchor timestamp: holds `input_done` while deferred, `compose_done` until
    /// `mark_admitted`, then actual mailbox admission time until `stdout.flush()` completes.
    pub(in crate::client) present_queued_at: Instant,
}

impl InputTrace {
    /// Coalesces two input traces whose frames merged before presentation,
    /// keeping the oldest `read_at` and worst stage timings so lag is never masked.
    pub(in crate::client) fn coalesce(older: Self, newer: Self) -> Self {
        Self {
            read_at: older.read_at.min(newer.read_at),
            queue_us: older.queue_us.max(newer.queue_us),
            handle_us: older.handle_us.max(newer.handle_us),
            compose_us: older.compose_us.max(newer.compose_us),
            present_us: older.present_us.max(newer.present_us),
            deferred_by_output_busy: older.deferred_by_output_busy || newer.deferred_by_output_busy,
            present_queued_at: older.present_queued_at.min(newer.present_queued_at),
        }
    }

    /// Finalizes `compose_us` from original `input_done` through `compose_done` when a
    /// deferred trace completes composition, and re-anchors `present_queued_at` at `compose_done`.
    pub(in crate::client) fn finish_compose(&mut self, compose_done: Instant) {
        let compose = compose_done.saturating_duration_since(self.present_queued_at);
        self.compose_us = self
            .compose_us
            .max(u64::try_from(compose.as_micros()).unwrap_or(u64::MAX));
        self.present_queued_at = compose_done;
    }

    /// Marks actual mailbox admission on `host-output`: measures `present_ms` from
    /// compose completion to queue admission and anchors `output_ms` from admission.
    pub(in crate::client) fn mark_admitted(&mut self, admitted_at: Instant) {
        let present = admitted_at.saturating_duration_since(self.present_queued_at);
        self.present_us = u64::try_from(present.as_micros()).unwrap_or(u64::MAX);
        self.present_queued_at = admitted_at;
        INPUT_PRESENT.record_quiet(present);
    }
}

/// Returns true iff `event` represents interactive keyboard input (key press/repeat,
/// text commit, or paste) rather than key release, focus, palette, mouse, or geometry replies.
#[cfg(unix)]
pub(in crate::client) fn is_keystroke_raw_event(
    event: &crate::protocol::keys::host::RawInputEvent,
) -> bool {
    use crate::protocol::keys::host::RawInputEvent;
    match event {
        RawInputEvent::Key(key) => key.kind != crossterm::event::KeyEventKind::Release,
        RawInputEvent::Text(_) | RawInputEvent::Paste(_) => true,
        _ => false,
    }
}

#[cfg(windows)]
pub(in crate::client) fn has_keystroke_client_event(
    events: &[crate::protocol::wire::ClientInputEvent],
) -> bool {
    use crate::protocol::wire::{ClientInputEvent, ClientKeyKind};
    events.iter().any(|event| match event {
        ClientInputEvent::Key { kind, .. } => *kind != ClientKeyKind::Release,
        ClientInputEvent::TextCommit(_) | ClientInputEvent::Paste { .. } => true,
        _ => false,
    })
}

/// Deterministic causal category for a slow keystroke (`>= 50 ms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlowInputCause {
    UiLoopBlocked,
    RenderBound,
    TerminalOutputBound,
    HostCpuStarved,
    InputHandlerBound,
}

impl SlowInputCause {
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::UiLoopBlocked => "ui_loop_blocked",
            Self::RenderBound => "render_bound",
            Self::TerminalOutputBound => "terminal_output_bound",
            Self::HostCpuStarved => "host_cpu_starved",
            Self::InputHandlerBound => "input_handler_bound",
        }
    }
}

/// Numeric stage timings for causal classification (all in milliseconds).
#[derive(Clone, Copy, Debug)]
pub(crate) struct SlowInputStages {
    pub(crate) e2e_ms: f64,
    pub(crate) queue_ms: f64,
    pub(crate) handle_ms: f64,
    pub(crate) compose_ms: f64,
    pub(crate) present_ms: f64,
    pub(crate) output_ms: f64,
    pub(crate) deferred_by_output_busy: bool,
    pub(crate) last_slow_ui_ms: Option<f64>,
    pub(crate) watchdog_lag_ms: f64,
}

/// Deterministic causal classifier for `slow_input` attribution.
pub(crate) fn classify_slow_input(s: &SlowInputStages) -> SlowInputCause {
    let e2e = s.e2e_ms.max(0.1);
    let render_ms = s.compose_ms + s.present_ms;

    // 1. OS scheduler starvation if the watchdog thread itself was starved >= 50ms
    // and no single Bus stage explains the bulk of the delay.
    let ui_blocked = s.queue_ms > 0.5 * e2e
        && s.last_slow_ui_ms
            .is_some_and(|slow_ms| slow_ms >= 0.5 * s.queue_ms);
    if ui_blocked {
        return SlowInputCause::UiLoopBlocked;
    }
    if s.watchdog_lag_ms >= 50.0
        && s.queue_ms < 0.7 * e2e
        && render_ms < 0.7 * e2e
        && s.output_ms < 0.7 * e2e
        && s.handle_ms < 0.7 * e2e
    {
        return SlowInputCause::HostCpuStarved;
    }
    if s.queue_ms >= render_ms && s.queue_ms >= s.output_ms && s.queue_ms >= s.handle_ms {
        if s.watchdog_lag_ms >= 50.0 {
            return SlowInputCause::HostCpuStarved;
        }
        return SlowInputCause::UiLoopBlocked;
    }
    if render_ms >= s.output_ms && render_ms >= s.handle_ms {
        if s.deferred_by_output_busy {
            return SlowInputCause::TerminalOutputBound;
        }
        return SlowInputCause::RenderBound;
    }
    if s.output_ms >= s.handle_ms {
        return SlowInputCause::TerminalOutputBound;
    }
    SlowInputCause::InputHandlerBound
}

/// Records the final `output_ms` and `e2e_ms` timers after `stdout.flush()` completes
/// on `host-output`, updates the live overlay keystroke histogram, and emits a rate-limited
/// `slow_input` record when `e2e_ms >= 50 ms`.
pub(in crate::client) fn complete_input_trace(trace: InputTrace, flushed_at: Instant) {
    let output = flushed_at.saturating_duration_since(trace.present_queued_at);
    let e2e = flushed_at.saturating_duration_since(trace.read_at);
    INPUT_OUTPUT.record_quiet(output);
    INPUT_E2E.record_quiet(e2e);

    let e2e_us = u64::try_from(e2e.as_micros()).unwrap_or(u64::MAX);
    OVERLAY_KEY_HIST.record_us(e2e_us);
    OVERLAY_KEY_MAX_US.fetch_max(e2e_us, Ordering::Relaxed);

    let e2e_ms = round_ms_us(e2e_us);
    if e2e_ms < SLOW_INPUT_THRESHOLD_MS {
        return;
    }
    if !allow_slow_input_emit(now_us()) {
        return;
    }

    let output_us = u64::try_from(output.as_micros()).unwrap_or(u64::MAX);
    let queue_ms = round_ms_us(trace.queue_us);
    let handle_ms = round_ms_us(trace.handle_us);
    let compose_ms = round_ms_us(trace.compose_us);
    let present_ms = round_ms_us(trace.present_us);
    let output_ms = round_ms_us(output_us);
    let watchdog_lag_ms = last_watchdog_lag_ms();
    let last_slow_ui = super::UI_LOOP.last_slow(RECENT_UI_STALL_WINDOW);
    let (last_slow_ui_stage, last_slow_ui_ms) = match last_slow_ui {
        Some((stage, ms)) if !stage.is_empty() => (Some(stage), Some(ms)),
        _ => (None, None),
    };
    let cause = classify_slow_input(&SlowInputStages {
        e2e_ms,
        queue_ms,
        handle_ms,
        compose_ms,
        present_ms,
        output_ms,
        deferred_by_output_busy: trace.deferred_by_output_busy,
        last_slow_ui_ms,
        watchdog_lag_ms,
    });
    let ctx = context();
    let mut record = serde_json::json!({
        "kind": "slow_input",
        "e2e_ms": e2e_ms,
        "queue_ms": queue_ms,
        "handle_ms": handle_ms,
        "compose_ms": compose_ms,
        "present_ms": present_ms,
        "output_ms": output_ms,
        "cause": cause.as_str(),
        "watchdog_lag_ms": watchdog_lag_ms,
        "profile": env!("BUS_BUILD_PROFILE"),
    });
    if let Some(obj) = record.as_object_mut() {
        if let Some(stage) = last_slow_ui_stage {
            obj.insert("last_slow_ui_stage".into(), serde_json::json!(stage));
        }
        if let Some(ms) = last_slow_ui_ms {
            obj.insert("last_slow_ui_ms".into(), serde_json::json!(ms));
        }
        if let Some(c) = ctx {
            if c.load1.is_finite() {
                obj.insert(
                    "load1".into(),
                    serde_json::json!((c.load1 * 100.0).round() / 100.0),
                );
            }
            if c.cpu_pct.is_finite() {
                obj.insert(
                    "client_cpu_pct".into(),
                    serde_json::json!((c.cpu_pct * 10.0).round() / 10.0),
                );
            }
        }
    }
    append_event(record);
}

fn allow_slow_input_emit(now: u64) -> bool {
    let last = LAST_SLOW_INPUT_US.load(Ordering::Relaxed);
    if last != 0 && now.saturating_sub(last) < SLOW_INPUT_MIN_INTERVAL_US {
        return false;
    }
    LAST_SLOW_INPUT_US
        .compare_exchange(last, now, Ordering::AcqRel, Ordering::Relaxed)
        .is_ok()
}

/// Drains the live overlay keystroke histogram and returns `p95` in milliseconds
/// if any keystroke frames completed since the previous sample.
pub(in crate::client) fn take_overlay_key_p95_ms() -> Option<f64> {
    let buckets = OVERLAY_KEY_HIST.take();
    let max_us = OVERLAY_KEY_MAX_US.swap(0, Ordering::Relaxed);
    let max_ms = (max_us > 0).then(|| round_ms_us(max_us));
    percentile_ms(&buckets, 0.95, max_ms)
}

#[inline]
fn round_ms_us(us: u64) -> f64 {
    (us / 100) as f64 / 10.0
}

#[cfg(test)]
#[path = "tests/input_trace_test.rs"]
mod tests;
