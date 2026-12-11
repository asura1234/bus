//! `bus perf`: summarizes the session's perf JSONL files after a freeze or lag spike.
//!
//! It reads files only, so it works while Bus is hung or after it exited.
use serde_json::Value;
use std::io::Write as _;
use std::path::Path;

use crate::utils::perf::reader::{read_records, ts, ROLES};
use crate::utils::perf::summary::{summarize_records_with_priors, PerfSummary};

#[cfg(test)]
use crate::utils::perf::reader;

/// A timer or a perf-thread wake-up this late marks a window as slow.
const SLOW_MS: f64 = 100.0;
const DEFAULT_SINCE_MS: u64 = 30 * 60_000;
const SUMMARY_DEFAULT_SINCE_MS: u64 = 15 * 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PerfMode {
    Default,
    Summary,
    Input,
    Stalls,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PerfInvocation {
    mode: PerfMode,
    since_ms: Option<u64>,
}

pub(super) fn run(data_dir: &Path, args: &[String]) -> std::io::Result<()> {
    let invocation = parse_args(args).map_err(std::io::Error::other)?;
    let from_ms = invocation
        .since_ms
        .map(|since| crate::utils::time::now_ms().saturating_sub(since));
    let span = invocation.since_ms.map_or("all records".to_owned(), |ms| {
        format!("last {} min", ms / 60_000)
    });
    let perf_dir = data_dir.join("perf");
    let mut stdout = std::io::stdout().lock();
    writeln!(stdout, "perf: {} ({span})", perf_dir.display())?;
    stdout.flush()?;
    let scan = read_records(data_dir, from_ms);
    let summary =
        summarize_records_with_priors(&scan.records, &scan.prior_run_starts, Some(&perf_dir));
    let body = match invocation.mode {
        PerfMode::Default => format!(
            "{}\n{}",
            format_summary(&summary),
            summarize(&scan.records, local_clock)
        ),
        PerfMode::Summary => format_summary(&summary),
        PerfMode::Input => format_input(&summary, local_clock),
        PerfMode::Stalls => format_stalls(&summary),
    };
    writeln!(stdout, "{} records\n{}", scan.records.len(), body)?;
    let stats = scan.stats;
    writeln!(
        std::io::stderr().lock(),
        "perf scan: read {} files, skipped {} archives; read {} records, skipped {} records, invalid {} records, unreadable {} files",
        stats.files_read,
        stats.archives_skipped,
        stats.records_read,
        stats.records_skipped,
        stats.invalid,
        stats.unreadable,
    )?;
    Ok(())
}

fn local_clock(ts_ms: u64) -> String {
    i64::try_from(ts_ms / 1_000)
        .ok()
        .and_then(crate::platform::local_datetime_at)
        .map_or_else(
            || format!("{ts_ms}ms"),
            |time| {
                format!(
                    "{:02}-{:02} {:02}:{:02}:{:02}",
                    u8::from(time.month()),
                    time.day(),
                    time.hour(),
                    time.minute(),
                    time.second()
                )
            },
        )
}

fn parse_args(args: &[String]) -> Result<PerfInvocation, String> {
    const USAGE: &str =
        "usage: bus perf [summary | input | stalls] [--since <minutes>m|<hours>h | --all]";
    let (mode, rest, default_since) = match args.first().map(String::as_str) {
        Some("summary") => (PerfMode::Summary, &args[1..], SUMMARY_DEFAULT_SINCE_MS),
        Some("input") => (PerfMode::Input, &args[1..], SUMMARY_DEFAULT_SINCE_MS),
        Some("stalls") => (PerfMode::Stalls, &args[1..], DEFAULT_SINCE_MS),
        _ => (PerfMode::Default, args, DEFAULT_SINCE_MS),
    };
    let since_ms = parse_since_with_default(rest, default_since, USAGE)?;
    Ok(PerfInvocation { mode, since_ms })
}

/// `--since 30m|2h`, `--all`, or nothing (the last 30 minutes), as milliseconds.
#[cfg(test)]
fn parse_since(args: &[String]) -> Result<Option<u64>, String> {
    const USAGE: &str = "usage: bus perf [--since <minutes>m|<hours>h | --all]";
    parse_since_with_default(args, DEFAULT_SINCE_MS, USAGE)
}

fn parse_since_with_default(
    args: &[String],
    default_ms: u64,
    usage: &str,
) -> Result<Option<u64>, String> {
    match args {
        [] => Ok(Some(default_ms)),
        [flag] if flag == "--all" => Ok(None),
        [flag, value] if flag == "--since" => {
            let (number, unit_ms) = if let Some(minutes) = value.strip_suffix('m') {
                (minutes, 60_000)
            } else if let Some(hours) = value.strip_suffix('h') {
                (hours, 3_600_000)
            } else {
                return Err(usage.into());
            };
            let number: u64 = number.parse().map_err(|_| usage.to_owned())?;
            Ok(Some(number.saturating_mul(unit_ms)))
        }
        _ => Err(usage.into()),
    }
}

/// Concise 1-screen triage report (`bus perf summary`).
pub(super) fn format_summary(summary: &PerfSummary) -> String {
    let mut out = String::new();
    let profile = summary.profile.as_deref().unwrap_or("unknown");
    let sha = summary
        .build_sha
        .as_deref()
        .map(|s| &s[..s.len().min(8)])
        .unwrap_or("?");
    let ver = summary.version.as_deref().unwrap_or("?");
    let profile_note = if profile == "debug" {
        " [WARN: debug build]"
    } else {
        ""
    };
    out.push_str(&format!(
        "build: profile={profile}{profile_note} sha={sha} version={ver} windows={} (client {}, server {})\n",
        summary.window_count, summary.client_windows, summary.server_windows
    ));

    let h = &summary.host;
    let mut host_parts = Vec::new();
    if let Some(cpus) = h.cpus {
        if let (Some(p50), Some(max)) = (h.load1_p50, h.load1_max) {
            host_parts.push(format!("load1 p50={p50:.1} max={max:.1}/{cpus}c"));
        }
    }
    if let Some(sys) = h.sys_cpu_p50 {
        host_parts.push(format!("sys_cpu p50={sys:.1}%"));
    }
    if let (Some(p50), Some(p95)) = (h.client_cpu_p50, h.client_cpu_p95) {
        host_parts.push(format!("client_cpu p50={p50:.1}% p95={p95:.1}%"));
    }
    if let (Some(p50), Some(p95)) = (h.server_cpu_p50, h.server_cpu_p95) {
        host_parts.push(format!("server_cpu p50={p50:.1}% p95={p95:.1}%"));
    }
    if let (Some(p95), Some(max)) = (h.watchdog_lag_p95, h.watchdog_lag_max) {
        host_parts.push(format!("watchdog_lag p95={p95:.1}ms max={max:.1}ms"));
    }
    if !host_parts.is_empty() {
        out.push_str(&format!("host: {}\n", host_parts.join(" | ")));
    }

    let inp = &summary.input;
    if inp.samples > 0 {
        out.push_str(&format!(
            "interactive latency (n={}): e2e p50={} p95={} p99={} max={}\n",
            inp.samples,
            opt_ms(inp.e2e_p50_ms),
            opt_ms(inp.e2e_p95_ms),
            opt_ms(inp.e2e_p99_ms),
            opt_ms(inp.e2e_max_ms),
        ));
        out.push_str(&format!(
            "  stages (p95): queue={} handle={} compose={} present={} output={}\n",
            opt_ms(inp.queue_p95_ms),
            opt_ms(inp.handle_p95_ms),
            opt_ms(inp.compose_p95_ms),
            opt_ms(inp.present_p95_ms),
            opt_ms(inp.output_p95_ms),
        ));
        if inp.slow_input_count > 0 {
            let causes: Vec<String> = inp
                .causes
                .iter()
                .take(5)
                .map(|c| format!("{}={}", c.cause, c.count))
                .collect();
            let detail = if causes.is_empty() {
                String::new()
            } else {
                format!(
                    " (sampled {}/{}: {})",
                    inp.slow_input_sampled_count,
                    inp.slow_input_count,
                    causes.join(", ")
                )
            };
            out.push_str(&format!(
                "  slow_input (>=50ms): {}{detail}\n",
                inp.slow_input_count
            ));
        }
    } else {
        out.push_str("interactive latency: no keystroke samples in window\n");
    }

    if !summary.top_timers.is_empty() {
        out.push_str("top timers (by ms/s budget):\n");
        for t in summary.top_timers.iter().take(10) {
            out.push_str(&format!(
                "  {:<6} {:<30} {:>6.1}ms/s  n={:<6} avg={:>5.1}ms p95={:<7} max={:>6.1}ms >=100ms={}\n",
                t.role,
                t.name,
                t.ms_per_sec,
                t.count,
                t.avg_ms,
                opt_ms(t.p95_ms),
                t.max_ms,
                t.ge100ms,
            ));
        }
    }

    if !summary.top_threads.is_empty() {
        out.push_str("top thread groups:\n");
        for th in summary.top_threads.iter().take(8) {
            out.push_str(&format!(
                "  {:<6} {:<20} p50={:>5.1}%  p95={:>5.1}%  max={:>5.1}%\n",
                th.role, th.group, th.p50_cpu_pct, th.p95_cpu_pct, th.max_cpu_pct
            ));
        }
    }

    if summary.total_stalls > 0 {
        out.push_str(&format!(
            "stalls: total={} (client {}, coordinator {}, server {})\n",
            summary.total_stalls,
            summary.client_stalls,
            summary.coordinator_stalls,
            summary.server_stalls
        ));
        for group in summary.stalls.iter().take(5) {
            let ongoing = if group.ongoing_count > 0 {
                format!(" ongoing={}", group.ongoing_count)
            } else {
                String::new()
            };
            out.push_str(&format!(
                "  {} {} stage={} count={}{ongoing} p50={} p95={} max={}ms\n",
                group.role,
                group.loop_name,
                group.stage,
                group.count,
                opt_ms_int(group.p50_ms),
                opt_ms_int(group.p95_ms),
                group.max_ms
            ));
        }
    } else {
        out.push_str("stalls: none\n");
    }

    if !summary.hints.is_empty() {
        out.push_str("diagnosis hints:\n");
        for hint in &summary.hints {
            out.push_str(&format!("  - {hint}\n"));
        }
    }
    out
}

/// Worst `slow_input` events with stage breakdown and cause (`bus perf input`).
pub(super) fn format_input(summary: &PerfSummary, clock: fn(u64) -> String) -> String {
    let mut out = String::new();
    let inp = &summary.input;
    out.push_str(&format!(
        "keystroke-to-render (n={}): p50={} p95={} p99={} max={}\n",
        inp.samples,
        opt_ms(inp.e2e_p50_ms),
        opt_ms(inp.e2e_p95_ms),
        opt_ms(inp.e2e_p99_ms),
        opt_ms(inp.e2e_max_ms),
    ));
    if summary.slow_inputs.is_empty() {
        out.push_str("slow_input (>=50ms): none\n");
        return out;
    }
    out.push_str(&format!(
        "worst slow_input events ({} total):\n",
        summary.slow_inputs.len()
    ));
    for item in summary.slow_inputs.iter().take(25) {
        let mut extra = Vec::new();
        if let Some(stage) = &item.last_slow_ui_stage {
            if let Some(ms) = item.last_slow_ui_ms {
                extra.push(format!("ui_stage={stage}({ms:.0}ms)"));
            } else {
                extra.push(format!("ui_stage={stage}"));
            }
        }
        if let Some(lag) = item.watchdog_lag_ms {
            extra.push(format!("lag={lag:.1}ms"));
        }
        if let Some(load) = item.load1 {
            extra.push(format!("load1={load:.1}"));
        }
        let suffix = if extra.is_empty() {
            String::new()
        } else {
            format!(" | {}", extra.join(" "))
        };
        out.push_str(&format!(
            "  {} e2e={:.1}ms cause={} [q={:.1} h={:.1} c={:.1} p={:.1} o={:.1}]{suffix}\n",
            clock(item.ts_ms),
            item.e2e_ms,
            item.cause,
            item.queue_ms,
            item.handle_ms,
            item.compose_ms,
            item.present_ms,
            item.output_ms,
        ));
    }
    out
}

/// Grouped stalls + top `bus::` stack frames from captured dumps (`bus perf stalls`).
pub(super) fn format_stalls(summary: &PerfSummary) -> String {
    let mut out = String::new();
    if summary.stalls.is_empty() {
        out.push_str("stalls: none\n");
        return out;
    }
    out.push_str(&format!(
        "stalls by (role, loop, stage) — total={} (client {}, coordinator {}, server {}):\n",
        summary.total_stalls,
        summary.client_stalls,
        summary.coordinator_stalls,
        summary.server_stalls,
    ));
    for group in &summary.stalls {
        let ongoing = if group.ongoing_count > 0 {
            format!(" ongoing={}", group.ongoing_count)
        } else {
            String::new()
        };
        out.push_str(&format!(
            "  {} {} stage={} count={}{ongoing} p50={} p95={} max={}ms\n",
            group.role,
            group.loop_name,
            group.stage,
            group.count,
            opt_ms_int(group.p50_ms),
            opt_ms_int(group.p95_ms),
            group.max_ms,
        ));
        for cap in &group.captures {
            out.push_str(&format!(
                "    capture: perf/{} (busy {}ms)\n",
                cap.file, cap.busy_ms
            ));
            for frame in &cap.top_frames {
                out.push_str(&format!("      {:>5}  {}\n", frame.samples, frame.frame));
            }
        }
    }
    out
}

fn opt_ms_int(value: Option<f64>) -> String {
    value.map_or_else(|| "n/a".into(), |ms| format!("{ms:.0}ms"))
}

fn opt_ms(value: Option<f64>) -> String {
    value.map_or_else(|| "n/a".into(), |ms| format!("{ms:.1}ms"))
}

fn summarize(records: &[Value], clock: fn(u64) -> String) -> String {
    let mut out = String::new();
    let stalls: Vec<String> = records
        .iter()
        .filter(|record| record["kind"] == "stall")
        .map(|record| stall_line(record, clock))
        .collect();
    section(&mut out, "stalls", "", &stalls);
    let slow: Vec<String> = records
        .iter()
        .filter(|record| record["kind"] == "window" && is_slow(record))
        .map(|record| window_line(record, clock))
        .collect();
    section(
        &mut out,
        "slow windows",
        " (a timer or the perf thread >= 100 ms)",
        &slow,
    );
    // Several clients can share a role file; peaks are per process.
    let mut processes: Vec<(&str, u64)> = records
        .iter()
        .filter(|record| record["kind"] == "window")
        .map(|record| (text(&record["role"]), record["pid"].as_u64().unwrap_or(0)))
        .collect();
    processes.sort_by_key(|(role, pid)| (ROLES.iter().position(|r| r == role), *pid));
    processes.dedup();
    for (role, pid) in processes {
        let windows: Vec<&Value> = records
            .iter()
            .filter(|record| {
                record["kind"] == "window"
                    && record["role"] == role
                    && record["pid"].as_u64().unwrap_or(0) == pid
            })
            .collect();
        out.push_str(&peaks_line(&format!("{role} pid {pid}"), &windows, clock));
    }
    out
}

fn section(out: &mut String, title: &str, note: &str, lines: &[String]) {
    if lines.is_empty() {
        out.push_str(&format!("{title}: none\n"));
        return;
    }
    out.push_str(&format!("{title}{note}:\n"));
    for line in lines {
        out.push_str(&format!("  {line}\n"));
    }
}

fn stall_line(record: &Value, clock: fn(u64) -> String) -> String {
    let head = format!(
        "{} {} {}",
        clock(ts(record)),
        text(&record["role"]),
        text(&record["loop"])
    );
    let busy = record["busy_ms"].as_u64().unwrap_or(0);
    let stage = text(&record["stage"]);
    match record["state"].as_str() {
        Some("began") => format!("{head} blocked in {stage} ({busy} ms so far)"),
        Some("moved") => format!("{head} still blocked, now in {stage} ({busy} ms so far)"),
        Some("ended") => format!("{head} resumed after {busy} ms ({stage})"),
        Some("capture") if record["ok"] == true => format!(
            "{head} stacks captured after {busy} ms in {stage}: perf/{}",
            text(&record["file"])
        ),
        Some("capture") => format!("{head} stack capture after {busy} ms in {stage} failed"),
        _ => format!("{head} {record}"),
    }
}

fn max_ms(timer: &Value) -> f64 {
    timer["max_ms"].as_f64().unwrap_or(0.0)
}

fn is_slow(record: &Value) -> bool {
    let slow_timer = record["timers"]
        .as_object()
        .is_some_and(|timers| timers.values().any(|timer| max_ms(timer) >= SLOW_MS));
    slow_timer || record["watchdog_lag_max_ms"].as_f64().unwrap_or(0.0) >= SLOW_MS
}

fn window_line(record: &Value, clock: fn(u64) -> String) -> String {
    let mut line = format!(
        "{} {} {}",
        clock(ts(record)),
        text(&record["role"]),
        system_context(record)
    );
    let mut culprits: Vec<(&String, &Value)> = record["timers"]
        .as_object()
        .map(|timers| {
            timers
                .iter()
                .filter(|(_, timer)| max_ms(timer) >= SLOW_MS)
                .collect()
        })
        .unwrap_or_default();
    culprits.sort_by(|a, b| max_ms(b.1).total_cmp(&max_ms(a.1)));
    let culprits: Vec<String> = culprits
        .iter()
        .take(5)
        .map(|(name, timer)| format!("{name} max {:.0}ms (n{})", max_ms(timer), timer["n"]))
        .collect();
    if !culprits.is_empty() {
        line.push_str(&format!(" | {}", culprits.join(", ")));
    }
    let gauges: Vec<String> = record["gauges"]
        .as_object()
        .map(|gauges| {
            gauges
                .iter()
                .filter(|(_, gauge)| gauge["max"].as_u64().unwrap_or(0) > 0)
                .map(|(name, gauge)| format!("{name} {}", gauge["max"]))
                .collect()
        })
        .unwrap_or_default();
    if !gauges.is_empty() {
        line.push_str(&format!(" | {}", gauges.join(", ")));
    }
    line
}

fn system_context(record: &Value) -> String {
    let number = |key: &str| record[key].as_f64();
    let mut parts = Vec::new();
    if let Some(cpu) = number("cpu_pct") {
        parts.push(format!("cpu {cpu:.1}%"));
    }
    if let Some(sys) = number("sys_cpu_pct") {
        parts.push(format!("sys {sys:.1}%"));
    }
    if let Some(load) = number("load1") {
        parts.push(format!("load {load:.1}/{}", record["cpus"]));
    }
    if let Some(rss) = number("rss_mb") {
        parts.push(format!("rss {rss:.0}MB"));
    }
    if let Some(swap) = number("swap_used_mb") {
        parts.push(format!("swap {swap:.0}MB"));
    }
    if let Some(lag) = number("watchdog_lag_max_ms") {
        parts.push(format!("lag {lag:.0}ms"));
    }
    parts.join(" ")
}

fn peaks_line(role: &str, windows: &[&Value], clock: fn(u64) -> String) -> String {
    let peak = |key: &str| {
        windows
            .iter()
            .filter_map(|record| Some((record[key].as_f64()?, ts(record))))
            .max_by(|a, b| a.0.total_cmp(&b.0))
    };
    let parts: Vec<String> = [
        ("cpu_pct", "cpu", "%", 1),
        ("rss_mb", "rss", "MB", 0),
        ("fds", "fds", "", 0),
        ("threads", "threads", "", 0),
        ("load1", "load", "", 1),
        ("watchdog_lag_max_ms", "lag", "ms", 0),
    ]
    .into_iter()
    .filter_map(|(key, label, unit, decimals)| {
        let (value, at) = peak(key)?;
        Some(format!("{label} {value:.decimals$}{unit} at {}", clock(at)))
    })
    .collect();
    format!("{role} peaks: {}\n", parts.join(", "))
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("?")
}

#[cfg(test)]
#[path = "tests/perf_test.rs"]
mod tests;
