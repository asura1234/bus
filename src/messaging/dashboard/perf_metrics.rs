//! Read-only projection of `perf/{client,server}.jsonl` for the Dashboard Performance tab.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::utils::perf::reader::read_records;
use crate::utils::perf::summary::{summarize_records_with_priors, PerfSummary};

/// Default lookback window for `/perf-data` when no session reset baseline is set (30 minutes).
const DEFAULT_PERF_WINDOW_MS: u64 = 30 * 60_000;

#[derive(Debug, Clone, Serialize)]
pub(super) struct PerfDashboardPayload {
    pub(super) generated_at_ms: u64,
    pub(super) window_ms: u64,
    pub(super) records_read: u64,
    pub(super) summary: PerfSummary,
}

/// Resolves the perf base directory for a Bus session root.
///
/// Live sessions write perf files under `<root>/herdr-config/sessions/bus/perf`
/// (matching `crate::utils::paths::data_dir()`), while unit tests or direct roots
/// may place `perf/` directly under `<root>/perf`.
pub(super) fn perf_base_dir(root: &Path) -> PathBuf {
    let nested = root
        .join("herdr-config")
        .join("sessions")
        .join(crate::messaging::coordinator::DEFAULT_SESSION);
    if nested.join("perf").is_dir() {
        return nested;
    }
    if root.join("perf").is_dir() {
        return root.to_path_buf();
    }
    nested
}

/// Reads recent perf JSONL files under `root` without mutating any session files.
pub(super) fn snapshot(root: &Path, now_ms: u64, since_ms: Option<u64>) -> PerfDashboardPayload {
    let base = perf_base_dir(root);
    let default_from = now_ms.saturating_sub(DEFAULT_PERF_WINDOW_MS);
    let from_ms = match since_ms {
        Some(since) => Some(since.max(default_from)),
        None => Some(default_from),
    };
    let scan = read_records(&base, from_ms);
    let perf_dir = base.join("perf");
    let mut summary =
        summarize_records_with_priors(&scan.records, &scan.prior_run_starts, Some(&perf_dir));
    summary.top_timers.truncate(15);
    summary.top_threads.truncate(10);
    summary.stalls.truncate(20);
    // Dashboard shows the newest 25 slow keystrokes (CLI `bus perf input` stays worst-first).
    summary.slow_inputs.sort_by(|a, b| {
        b.ts_ms
            .cmp(&a.ts_ms)
            .then_with(|| b.e2e_ms.total_cmp(&a.e2e_ms))
    });
    summary.slow_inputs.truncate(25);
    PerfDashboardPayload {
        generated_at_ms: now_ms,
        window_ms: DEFAULT_PERF_WINDOW_MS,
        records_read: scan.records.len() as u64,
        summary,
    }
}
