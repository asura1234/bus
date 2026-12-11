//! Aggregated perf analytics shared by `bus perf` CLI views and the Dashboard Performance tab.
//!
//! Pure projection over `perf/{client,server}.jsonl` records (no I/O except optional
//! reading of referenced `stall-*.txt` stack dumps).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Serialize;
use serde_json::Value;

use super::histogram::{
    count_at_or_above_ms, merge_buckets, parse_buckets, percentiles_ms, BUCKET_COUNT,
};
use super::reader::read_stall_top_frames;

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PerfSummary {
    pub(crate) profile: Option<String>,
    pub(crate) build_sha: Option<String>,
    pub(crate) version: Option<String>,
    pub(crate) window_count: u64,
    pub(crate) client_windows: u64,
    pub(crate) server_windows: u64,
    pub(crate) host: HostSummary,
    pub(crate) input: InputLatencySummary,
    pub(crate) top_timers: Vec<TimerSummary>,
    pub(crate) top_threads: Vec<ThreadGroupSummary>,
    pub(crate) stalls: Vec<StallGroupSummary>,
    pub(crate) total_stalls: u64,
    pub(crate) client_stalls: u64,
    pub(crate) coordinator_stalls: u64,
    pub(crate) server_stalls: u64,
    pub(crate) slow_inputs: Vec<SlowInputEntry>,
    pub(crate) hints: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct HostSummary {
    pub(crate) cpus: Option<u64>,
    pub(crate) load1_p50: Option<f64>,
    pub(crate) load1_max: Option<f64>,
    pub(crate) sys_cpu_p50: Option<f64>,
    pub(crate) client_cpu_p50: Option<f64>,
    pub(crate) client_cpu_p95: Option<f64>,
    pub(crate) server_cpu_p50: Option<f64>,
    pub(crate) server_cpu_p95: Option<f64>,
    pub(crate) watchdog_lag_p95: Option<f64>,
    pub(crate) watchdog_lag_max: Option<f64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct InputLatencySummary {
    pub(crate) samples: u64,
    pub(crate) e2e_p50_ms: Option<f64>,
    pub(crate) e2e_p95_ms: Option<f64>,
    pub(crate) e2e_p99_ms: Option<f64>,
    pub(crate) e2e_max_ms: Option<f64>,
    pub(crate) queue_p95_ms: Option<f64>,
    pub(crate) handle_p95_ms: Option<f64>,
    pub(crate) compose_p95_ms: Option<f64>,
    pub(crate) present_p95_ms: Option<f64>,
    pub(crate) output_p95_ms: Option<f64>,
    pub(crate) slow_input_count: u64,
    pub(crate) slow_input_sampled_count: u64,
    pub(crate) causes: Vec<CauseCount>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CauseCount {
    pub(crate) cause: String,
    pub(crate) count: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct TimerSummary {
    pub(crate) role: String,
    pub(crate) name: String,
    pub(crate) count: u64,
    pub(crate) avg_ms: f64,
    pub(crate) ms_per_sec: f64,
    pub(crate) p50_ms: Option<f64>,
    pub(crate) p95_ms: Option<f64>,
    pub(crate) p99_ms: Option<f64>,
    pub(crate) max_ms: f64,
    pub(crate) ge16ms: u64,
    pub(crate) ge100ms: u64,
    pub(crate) ge1s: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct ThreadGroupSummary {
    pub(crate) role: String,
    pub(crate) group: String,
    pub(crate) p50_cpu_pct: f64,
    pub(crate) p95_cpu_pct: f64,
    pub(crate) max_cpu_pct: f64,
    pub(crate) windows: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StallGroupSummary {
    pub(crate) role: String,
    pub(crate) loop_name: String,
    pub(crate) stage: String,
    pub(crate) count: u64,
    pub(crate) ongoing_count: u64,
    pub(crate) p50_ms: Option<f64>,
    pub(crate) p95_ms: Option<f64>,
    pub(crate) max_ms: u64,
    pub(crate) captures: Vec<StallCaptureSummary>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StallCaptureSummary {
    pub(crate) file: String,
    pub(crate) busy_ms: u64,
    pub(crate) top_frames: Vec<StackFrameCount>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct StackFrameCount {
    pub(crate) frame: String,
    pub(crate) samples: u64,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct SlowInputEntry {
    pub(crate) ts_ms: u64,
    pub(crate) e2e_ms: f64,
    pub(crate) queue_ms: f64,
    pub(crate) handle_ms: f64,
    pub(crate) compose_ms: f64,
    pub(crate) present_ms: f64,
    pub(crate) output_ms: f64,
    pub(crate) cause: String,
    pub(crate) last_slow_ui_stage: Option<String>,
    pub(crate) last_slow_ui_ms: Option<f64>,
    pub(crate) watchdog_lag_ms: Option<f64>,
    pub(crate) load1: Option<f64>,
    pub(crate) profile: Option<String>,
}

#[derive(Default)]
struct TimerAcc {
    count: u64,
    total_ms: f64,
    max_ms: f64,
    ge16ms: u64,
    ge100ms: u64,
    ge1s: u64,
    buckets: [u64; BUCKET_COUNT],
    has_buckets: bool,
    has_unbucketed: bool,
}

#[derive(Default)]
struct StallEpisode {
    stage: String,
    ended_ms: Option<u64>,
    observed_ms: u64,
    captures: Vec<(String, u64)>,
}

#[derive(Default)]
struct ProcessSpan {
    windows: u64,
    explicit_ms: f64,
    has_explicit: bool,
    min_ts_ms: Option<u64>,
    max_ts_ms: Option<u64>,
}

impl ProcessSpan {
    fn elapsed_secs(&self) -> f64 {
        if self.has_explicit && self.explicit_ms > 0.0 {
            return self.explicit_ms / 1_000.0;
        }
        if let (Some(min), Some(max)) = (self.min_ts_ms, self.max_ts_ms) {
            if max > min {
                let span_ms = (max - min) as f64;
                let step_ms = if self.windows > 1 {
                    (span_ms / ((self.windows - 1) as f64)).clamp(1_000.0, 60_000.0)
                } else {
                    1_000.0
                };
                return (span_ms + step_ms) / 1_000.0;
            }
        }
        self.windows.max(1) as f64
    }
}

#[derive(Default)]
struct Collector {
    profile: Option<String>,
    build_sha: Option<String>,
    version: Option<String>,
    active_pids: BTreeSet<(String, u64)>,
    client_windows: u64,
    server_windows: u64,
    role_spans: BTreeMap<(String, u64), ProcessSpan>,
    cpus: Option<u64>,
    load1_samples: Vec<f64>,
    sys_cpu_samples: Vec<f64>,
    client_cpu_samples: Vec<f64>,
    server_cpu_samples: Vec<f64>,
    watchdog_lag_samples: Vec<f64>,
    timers: BTreeMap<(String, String), TimerAcc>,
    thread_samples: BTreeMap<(String, String), Vec<f64>>,
    stall_episodes: BTreeMap<(String, u64, String, u64), StallEpisode>,
    unkeyed_captures: BTreeMap<(String, String, String), Vec<(String, u64)>>,
    synthetic_stall_seq: u64,
    slow_inputs: Vec<SlowInputEntry>,
    cause_counts: BTreeMap<String, u64>,
}

impl Collector {
    fn ingest(&mut self, record: &Value) {
        if let (Some(role), Some(pid)) = (record["role"].as_str(), record["pid"].as_u64()) {
            self.active_pids.insert((role.to_owned(), pid));
        }
        match record["kind"].as_str() {
            Some("run_start") => self.ingest_run_start(record),
            Some("window") => self.ingest_window(record),
            Some("stall") => self.ingest_stall(record),
            Some("slow_input") => self.ingest_slow_input(record),
            _ => {}
        }
    }

    fn ingest_run_start(&mut self, record: &Value) {
        if let Some(p) = record["profile"].as_str() {
            self.profile = Some(p.to_owned());
        }
        if let Some(s) = record["build_sha"].as_str() {
            self.build_sha = Some(s.to_owned());
        }
        if let Some(v) = record["version"].as_str() {
            self.version = Some(v.to_owned());
        }
    }

    fn apply_prior_run_starts(&mut self, priors: &BTreeMap<(String, u64), Value>) {
        if self.profile.is_some() && self.build_sha.is_some() && self.version.is_some() {
            return;
        }
        let mut matched: Vec<&Value> = self
            .active_pids
            .iter()
            .filter_map(|key| priors.get(key))
            .collect();
        if matched.is_empty() && self.active_pids.is_empty() {
            matched = priors.values().collect();
        }
        matched.sort_by_key(|r| r["ts_ms"].as_u64().unwrap_or(0));
        for record in matched {
            if self.profile.is_none() {
                self.profile = record["profile"].as_str().map(str::to_owned);
            }
            if self.build_sha.is_none() {
                self.build_sha = record["build_sha"].as_str().map(str::to_owned);
            }
            if self.version.is_none() {
                self.version = record["version"].as_str().map(str::to_owned);
            }
        }
    }

    fn ingest_window(&mut self, record: &Value) {
        let role = record["role"].as_str().unwrap_or("unknown");
        let pid = record["pid"].as_u64().unwrap_or(0);
        if role == "client" {
            self.client_windows += 1;
            self.client_cpu_samples.extend(record["cpu_pct"].as_f64());
        } else if role == "server" {
            self.server_windows += 1;
            self.server_cpu_samples.extend(record["cpu_pct"].as_f64());
        }
        let span = self.role_spans.entry((role.to_owned(), pid)).or_default();
        span.windows += 1;
        if let Some(win_ms) = record["window_ms"].as_f64().filter(|v| *v > 0.0) {
            span.explicit_ms += win_ms;
            span.has_explicit = true;
        }
        if let Some(ts) = record["ts_ms"].as_u64().filter(|t| *t > 0) {
            span.min_ts_ms = Some(span.min_ts_ms.map_or(ts, |m| m.min(ts)));
            span.max_ts_ms = Some(span.max_ts_ms.map_or(ts, |m| m.max(ts)));
        }
        if let Some(c) = record["cpus"].as_u64() {
            self.cpus = Some(c);
        }
        self.load1_samples.extend(record["load1"].as_f64());
        self.sys_cpu_samples.extend(record["sys_cpu_pct"].as_f64());
        self.watchdog_lag_samples
            .extend(record["watchdog_lag_max_ms"].as_f64());
        self.ingest_window_timers(role, record);
        self.ingest_window_threads(role, record);
    }

    fn ingest_window_timers(&mut self, role: &str, record: &Value) {
        let Some(obj) = record["timers"].as_object() else {
            return;
        };
        for (name, val) in obj {
            let n = val["n"].as_u64().unwrap_or(0);
            let parsed_buckets = parse_buckets(&val["buckets"]);
            let bucket_sum: u64 = parsed_buckets
                .as_ref()
                .map_or(0, |b| b.iter().copied().sum());
            if n == 0 && bucket_sum == 0 {
                continue;
            }
            let acc = self
                .timers
                .entry((role.to_owned(), name.clone()))
                .or_default();
            acc.count = acc.count.saturating_add(n);
            if let Some(total_us) = val["total_us"].as_u64() {
                acc.total_ms += (total_us as f64) / 1_000.0;
            } else {
                acc.total_ms += val["avg_ms"].as_f64().unwrap_or(0.0) * (n as f64);
            }
            acc.max_ms = acc.max_ms.max(val["max_ms"].as_f64().unwrap_or(0.0));
            acc.ge16ms = acc
                .ge16ms
                .saturating_add(val["ge16ms"].as_u64().unwrap_or(0));
            acc.ge100ms = acc
                .ge100ms
                .saturating_add(val["ge100ms"].as_u64().unwrap_or(0));
            acc.ge1s = acc.ge1s.saturating_add(val["ge1s"].as_u64().unwrap_or(0));
            if let Some(buckets) = parsed_buckets {
                merge_buckets(&mut acc.buckets, &buckets);
                acc.has_buckets = true;
            } else {
                acc.has_unbucketed = true;
            }
        }
    }

    fn ingest_window_threads(&mut self, role: &str, record: &Value) {
        let Some(threads) = record["thread_cpu"].as_array() else {
            return;
        };
        let mut per_group: BTreeMap<String, f64> = BTreeMap::new();
        for thread in threads {
            let Some(pct) = thread["cpu_pct"].as_f64() else {
                continue;
            };
            let group = normalize_thread_group(thread["name"].as_str().unwrap_or("unknown"));
            *per_group.entry(group).or_insert(0.0) += pct;
        }
        for (group, pct) in per_group {
            self.thread_samples
                .entry((role.to_owned(), group))
                .or_default()
                .push(pct);
        }
    }

    fn ingest_stall(&mut self, record: &Value) {
        let state = record["state"].as_str().unwrap_or("");
        if !matches!(state, "began" | "moved" | "ended" | "capture")
            || (state == "capture" && record["ok"] != true)
        {
            return;
        }
        let role = record["role"].as_str().unwrap_or("unknown").to_owned();
        let pid = record["pid"].as_u64().unwrap_or(0);
        let loop_name = record["loop"].as_str().unwrap_or("unknown").to_owned();
        let stage = record["stage"].as_str().unwrap_or("unknown").to_owned();
        let busy_ms = record["busy_ms"].as_u64().unwrap_or(0);
        let explicit_id = record["stall_id"].as_u64().filter(|id| *id > 0);
        if state == "capture" && explicit_id.is_none() {
            if let Some(file) = record["file"].as_str() {
                self.unkeyed_captures
                    .entry((role, loop_name, stage))
                    .or_default()
                    .push((file.to_owned(), busy_ms));
            }
            return;
        }
        let stall_id = explicit_id.unwrap_or_else(|| {
            self.synthetic_stall_seq = self.synthetic_stall_seq.saturating_add(1);
            u64::MAX - self.synthetic_stall_seq
        });
        let ep = self
            .stall_episodes
            .entry((role, pid, loop_name, stall_id))
            .or_default();
        if ep.stage.is_empty() || state == "began" || state == "ended" {
            ep.stage = stage;
        }
        ep.observed_ms = ep.observed_ms.max(busy_ms);
        if state == "ended" {
            ep.ended_ms = Some(busy_ms);
        } else if state == "capture" {
            if let Some(file) = record["file"].as_str() {
                ep.captures.push((file.to_owned(), busy_ms));
            }
        }
    }

    fn ingest_slow_input(&mut self, record: &Value) {
        let cause = record["cause"].as_str().unwrap_or("unknown").to_owned();
        *self.cause_counts.entry(cause.clone()).or_insert(0) += 1;
        if self.profile.is_none() {
            self.profile = record["profile"].as_str().map(str::to_owned);
        }
        self.slow_inputs.push(SlowInputEntry {
            ts_ms: record["ts_ms"].as_u64().unwrap_or(0),
            e2e_ms: record["e2e_ms"].as_f64().unwrap_or(0.0),
            queue_ms: record["queue_ms"].as_f64().unwrap_or(0.0),
            handle_ms: record["handle_ms"].as_f64().unwrap_or(0.0),
            compose_ms: record["compose_ms"].as_f64().unwrap_or(0.0),
            present_ms: record["present_ms"].as_f64().unwrap_or(0.0),
            output_ms: record["output_ms"].as_f64().unwrap_or(0.0),
            cause,
            last_slow_ui_stage: record["last_slow_ui_stage"].as_str().map(str::to_owned),
            last_slow_ui_ms: record["last_slow_ui_ms"].as_f64(),
            watchdog_lag_ms: record["watchdog_lag_ms"].as_f64(),
            load1: record["load1"].as_f64(),
            profile: record["profile"].as_str().map(str::to_owned),
        });
    }

    fn role_elapsed_secs(&self, role: &str) -> f64 {
        let total: f64 = self
            .role_spans
            .iter()
            .filter(|((r, _), _)| r == role)
            .map(|(_, span)| span.elapsed_secs())
            .sum();
        if total > 0.0 {
            total
        } else {
            match role {
                "client" => self.client_windows.max(1) as f64,
                "server" => self.server_windows.max(1) as f64,
                _ => (self.client_windows + self.server_windows).max(1) as f64,
            }
        }
    }

    fn build_host(&self) -> HostSummary {
        HostSummary {
            cpus: self.cpus,
            load1_p50: vec_percentile(&self.load1_samples, 0.50),
            load1_max: vec_max(&self.load1_samples),
            sys_cpu_p50: vec_percentile(&self.sys_cpu_samples, 0.50),
            client_cpu_p50: vec_percentile(&self.client_cpu_samples, 0.50),
            client_cpu_p95: vec_percentile(&self.client_cpu_samples, 0.95),
            server_cpu_p50: vec_percentile(&self.server_cpu_samples, 0.50),
            server_cpu_p95: vec_percentile(&self.server_cpu_samples, 0.95),
            watchdog_lag_p95: vec_percentile(&self.watchdog_lag_samples, 0.95),
            watchdog_lag_max: vec_max(&self.watchdog_lag_samples),
        }
    }

    fn build_timers(&self) -> Vec<TimerSummary> {
        let mut out: Vec<TimerSummary> = self
            .timers
            .iter()
            .map(|((role, name), acc)| {
                let elapsed_secs = self.role_elapsed_secs(role);
                let pcts = (acc.has_buckets && !acc.has_unbucketed)
                    .then(|| percentiles_ms(&acc.buckets, Some(acc.max_ms)))
                    .flatten();
                TimerSummary {
                    role: role.clone(),
                    name: name.clone(),
                    count: acc.count,
                    avg_ms: round1(acc.total_ms / (acc.count.max(1) as f64)),
                    ms_per_sec: round1(acc.total_ms / elapsed_secs),
                    p50_ms: pcts.map(|t| t.0),
                    p95_ms: pcts.map(|t| t.1),
                    p99_ms: pcts.map(|t| t.2),
                    max_ms: round1(acc.max_ms),
                    ge16ms: acc.ge16ms,
                    ge100ms: acc.ge100ms,
                    ge1s: acc.ge1s,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.ms_per_sec
                .total_cmp(&a.ms_per_sec)
                .then_with(|| b.max_ms.total_cmp(&a.max_ms))
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    fn build_input(&self) -> InputLatencySummary {
        let find = |metric: &str| {
            self.timers
                .get(&("client".to_owned(), metric.to_owned()))
                .map(|acc| {
                    let pcts = (acc.has_buckets && !acc.has_unbucketed)
                        .then(|| percentiles_ms(&acc.buckets, Some(acc.max_ms)))
                        .flatten();
                    let ge50 = acc
                        .has_buckets
                        .then(|| count_at_or_above_ms(&acc.buckets, 50));
                    (acc.count, round1(acc.max_ms), pcts, ge50)
                })
        };
        let e2e = find("client.input.e2e_ms");
        let p95 = |m| find(m).and_then(|(_, _, p, _)| p.map(|t| t.1));
        let mut causes: Vec<CauseCount> = self
            .cause_counts
            .iter()
            .map(|(cause, &count)| CauseCount {
                cause: cause.clone(),
                count,
            })
            .collect();
        causes.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.cause.cmp(&b.cause)));
        let sampled = self.slow_inputs.len() as u64;
        let slow_input_count = e2e
            .and_then(|(_, _, _, ge50)| ge50)
            .map_or(sampled, |h| h.max(sampled));
        InputLatencySummary {
            samples: e2e.map_or(0, |(n, _, _, _)| n),
            e2e_p50_ms: e2e.and_then(|(_, _, p, _)| p.map(|t| t.0)),
            e2e_p95_ms: e2e.and_then(|(_, _, p, _)| p.map(|t| t.1)),
            e2e_p99_ms: e2e.and_then(|(_, _, p, _)| p.map(|t| t.2)),
            e2e_max_ms: e2e.map(|(_, max, _, _)| max),
            queue_p95_ms: p95("client.input.queue_ms"),
            handle_p95_ms: p95("client.input.handle_ms"),
            compose_p95_ms: p95("client.input.compose_ms"),
            present_p95_ms: p95("client.input.present_ms"),
            output_p95_ms: p95("client.input.output_ms"),
            slow_input_count,
            slow_input_sampled_count: sampled,
            causes,
        }
    }

    fn build_threads(&self) -> Vec<ThreadGroupSummary> {
        let mut out: Vec<ThreadGroupSummary> = self
            .thread_samples
            .iter()
            .filter_map(|((role, group), samples)| {
                Some(ThreadGroupSummary {
                    role: role.clone(),
                    group: group.clone(),
                    p50_cpu_pct: vec_percentile(samples, 0.50)?,
                    p95_cpu_pct: vec_percentile(samples, 0.95)?,
                    max_cpu_pct: vec_max(samples)?,
                    windows: samples.len() as u64,
                })
            })
            .collect();
        out.sort_by(|a, b| {
            b.p50_cpu_pct
                .total_cmp(&a.p50_cpu_pct)
                .then_with(|| b.p95_cpu_pct.total_cmp(&a.p95_cpu_pct))
                .then_with(|| a.group.cmp(&b.group))
        });
        out
    }

    fn build_stalls(&self, perf_dir: Option<&Path>) -> Vec<StallGroupSummary> {
        #[derive(Default)]
        struct GroupAcc {
            completed_ms: Vec<u64>,
            ongoing_count: u64,
            max_ms: u64,
            captures: Vec<(String, u64)>,
        }
        let mut groups: BTreeMap<(String, String, String), GroupAcc> = BTreeMap::new();
        for ((role, _pid, loop_name, _stall_id), ep) in &self.stall_episodes {
            let entry = groups
                .entry((role.clone(), loop_name.clone(), ep.stage.clone()))
                .or_default();
            if let Some(ended) = ep.ended_ms {
                entry.completed_ms.push(ended);
            } else {
                entry.ongoing_count += 1;
            }
            entry.max_ms = entry.max_ms.max(ep.observed_ms);
            entry.captures.extend(ep.captures.iter().cloned());
        }
        for (key, caps) in &self.unkeyed_captures {
            let entry = groups.entry(key.clone()).or_default();
            for (file, busy_ms) in caps {
                entry.max_ms = entry.max_ms.max(*busy_ms);
                entry.captures.push((file.clone(), *busy_ms));
            }
        }
        let mut out: Vec<StallGroupSummary> = groups
            .into_iter()
            .filter_map(|((role, loop_name, stage), acc)| {
                let count = (acc.completed_ms.len() as u64) + acc.ongoing_count;
                if count == 0 && acc.captures.is_empty() {
                    return None;
                }
                let values: Vec<f64> = acc.completed_ms.iter().map(|&v| v as f64).collect();
                let captures = acc
                    .captures
                    .into_iter()
                    .map(|(file, busy_ms)| {
                        let top_frames = perf_dir
                            .map(|dir| {
                                read_stall_top_frames(dir, &file, 5)
                                    .into_iter()
                                    .map(|(frame, samples)| StackFrameCount { frame, samples })
                                    .collect()
                            })
                            .unwrap_or_default();
                        StallCaptureSummary {
                            file,
                            busy_ms,
                            top_frames,
                        }
                    })
                    .collect();
                Some(StallGroupSummary {
                    role,
                    loop_name,
                    stage,
                    count,
                    ongoing_count: acc.ongoing_count,
                    p50_ms: vec_percentile(&values, 0.50),
                    p95_ms: vec_percentile(&values, 0.95),
                    max_ms: acc.max_ms,
                    captures,
                })
            })
            .collect();
        out.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| b.max_ms.cmp(&a.max_ms))
                .then_with(|| a.loop_name.cmp(&b.loop_name))
        });
        out
    }
}

/// Computes a full aggregated [`PerfSummary`] from scanned JSONL records.
pub(crate) fn summarize_records(records: &[Value], perf_dir: Option<&Path>) -> PerfSummary {
    summarize_records_with_priors(records, &BTreeMap::new(), perf_dir)
}

/// Same as [`summarize_records`], additionally resolving running build metadata from
/// pre-cutoff `run_start` records for PIDs active inside the selected window.
pub(crate) fn summarize_records_with_priors(
    records: &[Value],
    prior_run_starts: &BTreeMap<(String, u64), Value>,
    perf_dir: Option<&Path>,
) -> PerfSummary {
    let mut collector = Collector::default();
    for record in records {
        collector.ingest(record);
    }
    collector.apply_prior_run_starts(prior_run_starts);
    let host = collector.build_host();
    let top_timers = collector.build_timers();
    let input = collector.build_input();
    let top_threads = collector.build_threads();
    let stall_groups = collector.build_stalls(perf_dir);

    let (mut total_stalls, mut client_stalls, mut coordinator_stalls, mut server_stalls) =
        (0u64, 0u64, 0u64, 0u64);
    for group in &stall_groups {
        total_stalls = total_stalls.saturating_add(group.count);
        if group.loop_name.starts_with("client.") {
            client_stalls = client_stalls.saturating_add(group.count);
        } else if group.loop_name.starts_with("coordinator.") {
            coordinator_stalls = coordinator_stalls.saturating_add(group.count);
        } else if group.role == "server" || group.loop_name.starts_with("server.") {
            server_stalls = server_stalls.saturating_add(group.count);
        }
    }

    let mut slow_inputs = collector.slow_inputs;
    slow_inputs.sort_by(|a, b| {
        b.e2e_ms
            .total_cmp(&a.e2e_ms)
            .then_with(|| b.ts_ms.cmp(&a.ts_ms))
    });
    let hints = build_hints(
        collector.profile.as_deref(),
        &host,
        &input,
        &stall_groups,
        &top_threads,
    );
    PerfSummary {
        profile: collector.profile,
        build_sha: collector.build_sha,
        version: collector.version,
        window_count: collector.client_windows + collector.server_windows,
        client_windows: collector.client_windows,
        server_windows: collector.server_windows,
        host,
        input,
        top_timers,
        top_threads,
        stalls: stall_groups,
        total_stalls,
        client_stalls,
        coordinator_stalls,
        server_stalls,
        slow_inputs,
        hints,
    }
}

pub(crate) fn normalize_thread_group(name: &str) -> String {
    if name.starts_with("tokio-rt-worker") || name.starts_with("tokio-runtime") {
        "tokio-rt-worker".to_owned()
    } else if name.starts_with("bus-pty-") {
        "bus-pty-*".to_owned()
    } else if name.is_empty() {
        "unnamed".to_owned()
    } else {
        name.to_owned()
    }
}

fn build_hints(
    profile: Option<&str>,
    host: &HostSummary,
    input: &InputLatencySummary,
    stalls: &[StallGroupSummary],
    threads: &[ThreadGroupSummary],
) -> Vec<String> {
    let mut hints = Vec::new();
    if profile == Some("debug") {
        hints.push(
            "WARN: running debug build (opt-level=0 adds ~5-10x CPU overhead on hot loops)".into(),
        );
    }
    if let Some(p95) = input.e2e_p95_ms.filter(|v| *v >= 50.0) {
        let cause = input
            .causes
            .first()
            .map(|c| format!(" (top sampled cause: {} x{})", c.cause, c.count))
            .unwrap_or_default();
        hints.push(format!(
            "LATENCY: keystroke e2e p95 is {p95:.1}ms (>= 50ms budget){cause}"
        ));
    }
    if let Some(ui) = stalls
        .iter()
        .find(|s| s.loop_name == "client.ui_loop" && s.count > 0)
    {
        let p95 = ui
            .p95_ms
            .map_or_else(|| "ongoing".into(), |v| format!("{v:.0}ms"));
        hints.push(format!(
            "CULPRIT: client.ui_loop stalled {}x in stage={} (p95 {}, max {}ms)",
            ui.count, ui.stage, p95, ui.max_ms
        ));
    }
    if let Some(hot) = threads.iter().find(|t| t.p50_cpu_pct >= 100.0) {
        hints.push(format!(
            "CPU: {} {} threads using {:.1}% CPU p50 (p95 {:.1}%)",
            hot.role, hot.group, hot.p50_cpu_pct, hot.p95_cpu_pct
        ));
    }
    if let Some(lag) = host.watchdog_lag_p95.filter(|v| *v >= 50.0) {
        hints.push(format!(
            "HOST: watchdog wake lag p95 is {lag:.1}ms (OS scheduler starvation)"
        ));
    }
    hints
}

fn vec_percentile(samples: &[f64], q: f64) -> Option<f64> {
    let mut sorted: Vec<f64> = samples.iter().copied().filter(|v| v.is_finite()).collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    let idx = (((sorted.len() as f64) * q.clamp(0.0, 1.0)).ceil() as usize)
        .saturating_sub(1)
        .min(sorted.len() - 1);
    Some(round1(sorted[idx]))
}

fn vec_max(samples: &[f64]) -> Option<f64> {
    samples
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .max_by(f64::total_cmp)
        .map(round1)
}

#[inline]
fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}
