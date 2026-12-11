//! Fixed-bucket atomic latency histogram for lock-free percentile estimation.
//!
//! 24 buckets span `<1 ms` through `>10000 ms` with zero heap allocations on the
//! recording hot path (one `AtomicU64::fetch_add` per sample). Multi-window
//! percentile aggregation sums the per-window bucket arrays and estimates
//! p50 / p95 / p99 from the merged distribution.

use std::sync::atomic::{AtomicU64, Ordering};

/// Number of fixed latency buckets.
pub(crate) const BUCKET_COUNT: usize = 24;

/// Upper bounds in milliseconds for buckets `0..BUCKET_COUNT - 1`.
/// The final bucket (`BUCKET_COUNT - 1`) holds samples strictly above the last bound (`> 10000 ms`).
pub(crate) const BUCKET_UPPER_MS: [u64; BUCKET_COUNT - 1] = [
    1, 2, 4, 8, 12, 16, 24, 32, 50, 75, 100, 150, 200, 300, 500, 750, 1_000, 1_500, 2_000, 3_000,
    5_000, 7_500, 10_000,
];

/// Lock-free fixed-bucket atomic histogram stored inline inside [`super::Timer`].
pub(crate) struct AtomicHistogram {
    buckets: [AtomicU64; BUCKET_COUNT],
}

impl AtomicHistogram {
    pub(crate) const fn new() -> Self {
        Self {
            buckets: [const { AtomicU64::new(0) }; BUCKET_COUNT],
        }
    }

    /// Records a sample duration in microseconds with one relaxed atomic increment.
    #[inline]
    pub(crate) fn record_us(&self, us: u64) {
        let index = bucket_index_us(us);
        self.buckets[index].fetch_add(1, Ordering::Relaxed);
    }

    /// Drains and resets all buckets atomically.
    pub(crate) fn take(&self) -> [u64; BUCKET_COUNT] {
        let mut out = [0u64; BUCKET_COUNT];
        for (slot, bucket) in out.iter_mut().zip(&self.buckets) {
            *slot = bucket.swap(0, Ordering::Relaxed);
        }
        out
    }
}

/// Maps a duration in microseconds to its bucket index in `0..BUCKET_COUNT`.
#[inline]
pub(crate) fn bucket_index_us(us: u64) -> usize {
    for (index, &upper_ms) in BUCKET_UPPER_MS.iter().enumerate() {
        if us < upper_ms.saturating_mul(1_000) {
            return index;
        }
    }
    BUCKET_COUNT - 1
}

/// Adds `src` bucket counts into `dst` (multi-window merge).
#[cfg(test)]
pub(crate) fn merge_buckets(dst: &mut [u64; BUCKET_COUNT], src: &[u64; BUCKET_COUNT]) {
    for (d, s) in dst.iter_mut().zip(src.iter()) {
        *d = d.saturating_add(*s);
    }
}

/// Parses a JSON array of bucket counts (accepts exact length `BUCKET_COUNT`).
#[cfg(test)]
pub(crate) fn parse_buckets(value: &serde_json::Value) -> Option<[u64; BUCKET_COUNT]> {
    let items = value.as_array()?;
    if items.len() != BUCKET_COUNT {
        return None;
    }
    let mut out = [0u64; BUCKET_COUNT];
    for (slot, item) in out.iter_mut().zip(items.iter()) {
        *slot = item.as_u64()?;
    }
    Some(out)
}

/// Estimates percentile `quantile` (in `0.0..=1.0`, e.g. `0.50`, `0.95`, `0.99`)
/// in milliseconds from bucket counts, optionally clamped by an observed `max_ms`.
///
/// Uses linear interpolation within the target bucket so values are smooth and
/// monotonic, and caps the estimate at `max_ms` when known so estimates never
/// exceed the true observed maximum.
pub(crate) fn percentile_ms(
    buckets: &[u64; BUCKET_COUNT],
    quantile: f64,
    max_ms: Option<f64>,
) -> Option<f64> {
    let total: u64 = buckets.iter().copied().sum();
    if total == 0 {
        return None;
    }
    let q = quantile.clamp(0.0, 1.0);
    let target = ((total as f64) * q).ceil().max(1.0) as u64;
    let mut cumulative = 0u64;
    for (index, &count) in buckets.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let prev = cumulative;
        cumulative = cumulative.saturating_add(count);
        if cumulative >= target {
            let lower = if index == 0 {
                0.0
            } else {
                BUCKET_UPPER_MS[index - 1] as f64
            };
            let upper = if index < BUCKET_UPPER_MS.len() {
                BUCKET_UPPER_MS[index] as f64
            } else {
                max_ms
                    .filter(|m| m.is_finite() && *m > lower)
                    .unwrap_or(lower * 1.5)
            };
            let within = (target - prev) as f64 / (count as f64);
            let mut estimate = lower + (upper - lower) * within;
            if let Some(max) = max_ms.filter(|m| m.is_finite() && *m >= 0.0) {
                estimate = estimate.min(max);
            }
            return Some((estimate * 10.0).round() / 10.0);
        }
    }
    max_ms.filter(|m| m.is_finite())
}

/// Convenience triple `(p50_ms, p95_ms, p99_ms)` from bucket counts.
pub(crate) fn percentiles_ms(
    buckets: &[u64; BUCKET_COUNT],
    max_ms: Option<f64>,
) -> Option<(f64, f64, f64)> {
    Some((
        percentile_ms(buckets, 0.50, max_ms)?,
        percentile_ms(buckets, 0.95, max_ms)?,
        percentile_ms(buckets, 0.99, max_ms)?,
    ))
}

/// Counts samples in buckets whose lower bound is `>= threshold_ms`.
/// Only exact when `threshold_ms` is a bucket boundary (e.g. `50`).
#[cfg(test)]
pub(crate) fn count_at_or_above_ms(buckets: &[u64; BUCKET_COUNT], threshold_ms: u64) -> u64 {
    let start = bucket_index_us(threshold_ms.saturating_mul(1_000));
    buckets[start..].iter().copied().sum()
}

#[cfg(test)]
#[path = "tests/histogram_test.rs"]
mod histogram_test;
