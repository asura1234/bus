//! Read-only perf JSONL reader and stack-dump summarizer shared by `bus perf`
//! and the Delivery Dashboard Performance tab.

use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader};
use std::path::Path;

use serde_json::Value;

use crate::utils::logging::{archive_index, archived_files};

pub(crate) const ROLES: [&str; 2] = ["client", "server"];

#[derive(Default)]
pub(crate) struct Scan {
    pub(crate) records: Vec<Value>,
    /// Latest `run_start` metadata seen prior to `from_ms` keyed by `(role, pid)`,
    /// so long-running processes retain build identity (`profile`, `build_sha`, `version`)
    /// after startup ages past the metric cutoff.
    pub(crate) prior_run_starts: BTreeMap<(String, u64), Value>,
    pub(crate) stats: Stats,
}

#[derive(Default)]
pub(crate) struct Stats {
    pub(crate) files_read: u64,
    pub(crate) archives_skipped: u64,
    pub(crate) records_read: u64,
    pub(crate) records_skipped: u64,
    pub(crate) invalid: u64,
    pub(crate) unreadable: u64,
}

pub(crate) fn ts(record: &Value) -> u64 {
    record["ts_ms"].as_u64().unwrap_or(0)
}

pub(crate) fn read_records(data_dir: &Path, from_ms: Option<u64>) -> Scan {
    read_records_with(data_dir, from_ms, open)
}

pub(crate) fn open(path: &Path) -> io::Result<Box<dyn BufRead>> {
    let file = BufReader::new(std::fs::File::open(path)?);
    if path.extension().is_some_and(|ext| ext == "gz") {
        Ok(Box::new(BufReader::new(flate2::read::GzDecoder::new(file))))
    } else {
        Ok(Box::new(file))
    }
}

pub(crate) fn read_records_with(
    data_dir: &Path,
    from_ms: Option<u64>,
    mut open: impl FnMut(&Path) -> io::Result<Box<dyn BufRead>>,
) -> Scan {
    let dir = data_dir.join("perf");
    let mut scan = Scan::default();
    let mut skipped_archives: Vec<(&str, std::path::PathBuf)> = Vec::new();
    for role in ROLES {
        let live = dir.join(format!("{role}.jsonl"));
        for path in archived_files(&live)
            .into_iter()
            .chain(std::iter::once(live.clone()))
        {
            if path != live && skip_archive(&path, from_ms, &mut scan.stats) {
                skipped_archives.push((role, path));
                continue;
            }
            match open(&path) {
                Ok(reader) => {
                    scan.stats.files_read += 1;
                    read_lines(reader, from_ms, &mut scan);
                }
                Err(error) if path == live && error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => scan.stats.unreadable += 1,
            }
        }
    }
    if !skipped_archives.is_empty() {
        recover_archived_run_starts(&skipped_archives, &mut open, &mut scan);
    }
    scan.records.sort_by_key(ts);
    scan
}

fn recover_archived_run_starts(
    skipped_archives: &[(&str, std::path::PathBuf)],
    open: &mut impl FnMut(&Path) -> io::Result<Box<dyn BufRead>>,
    scan: &mut Scan,
) {
    let mut needed: std::collections::BTreeSet<(String, u64)> = std::collections::BTreeSet::new();
    let mut seen: std::collections::BTreeSet<(String, u64)> =
        scan.prior_run_starts.keys().cloned().collect();
    for rec in &scan.records {
        let (Some(role), Some(pid)) = (rec["role"].as_str(), rec["pid"].as_u64()) else {
            continue;
        };
        let key = (role.to_owned(), pid);
        if rec["kind"].as_str() == Some("run_start") {
            seen.insert(key);
        } else {
            needed.insert(key);
        }
    }
    needed.retain(|k| !seen.contains(k));
    if needed.is_empty() {
        return;
    }
    for (role, path) in skipped_archives.iter().rev() {
        if !needed.iter().any(|(r, _)| r == role) {
            continue;
        }
        let Ok(mut reader) = open(path) else { continue };
        let mut line = Vec::new();
        while reader.read_until(b'\n', &mut line).unwrap_or(0) > 0 {
            if line.windows(11).any(|w| w == b"\"run_start\"") {
                if let Ok(rec) = serde_json::from_slice::<Value>(&line) {
                    if rec["kind"].as_str() == Some("run_start") {
                        if let (Some(r), Some(pid)) = (rec["role"].as_str(), rec["pid"].as_u64()) {
                            let key = (r.to_owned(), pid);
                            if needed.contains(&key)
                                && scan
                                    .prior_run_starts
                                    .get(&key)
                                    .is_none_or(|p| ts(p) <= ts(&rec))
                            {
                                scan.prior_run_starts.insert(key, rec);
                            }
                        }
                    }
                }
            }
            line.clear();
        }
        needed.retain(|k| !scan.prior_run_starts.contains_key(k));
        if needed.is_empty() {
            break;
        }
    }
}

fn skip_archive(path: &Path, from_ms: Option<u64>, stats: &mut Stats) -> bool {
    let Some(from) = from_ms else { return false };
    let Some(index) = archive_index::read(path) else {
        return false;
    };
    if index.last_ts_ms >= from {
        return false;
    }
    stats.archives_skipped += 1;
    stats.records_skipped += index.records;
    stats.invalid += index.invalid;
    true
}

fn read_lines(mut reader: Box<dyn BufRead>, from_ms: Option<u64>, scan: &mut Scan) {
    let mut line = Vec::new();
    loop {
        match reader.read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => {
                scan.stats.unreadable += 1;
                break;
            }
        }
        match archive_index::timestamp(&line) {
            Ok(ts) => {
                scan.stats.records_read += 1;
                if from_ms.is_some_and(|from| ts < from) {
                    scan.stats.records_skipped += 1;
                    // Retain pre-cutoff run_start metadata so long-running processes keep build identity.
                    if line.windows(11).any(|w| w == b"\"run_start\"") {
                        if let Ok(rec) = serde_json::from_slice::<Value>(&line) {
                            if rec["kind"].as_str() == Some("run_start") {
                                if let (Some(role), Some(pid)) =
                                    (rec["role"].as_str(), rec["pid"].as_u64())
                                {
                                    let key = (role.to_owned(), pid);
                                    if scan
                                        .prior_run_starts
                                        .get(&key)
                                        .is_none_or(|prev| super::reader::ts(prev) <= ts)
                                    {
                                        scan.prior_run_starts.insert(key, rec);
                                    }
                                }
                            }
                        }
                    }
                } else if let Ok(record) = serde_json::from_slice::<Value>(&line) {
                    scan.records.push(record);
                } else {
                    scan.stats.invalid += 1;
                }
            }
            Err(_) => scan.stats.invalid += 1,
        }
        line.clear();
    }
}

/// Extracts top `bus::` symbols with sample counts from a captured `stall-*.txt` dump
/// (macOS `/usr/bin/sample` output or backtrace text).
pub(crate) fn extract_top_bus_frames(text: &str, limit: usize) -> Vec<(String, u64)> {
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for line in text.lines() {
        let Some((samples, symbol)) = parse_bus_frame_line(line) else {
            continue;
        };
        let entry = counts.entry(symbol).or_insert(0);
        *entry = (*entry).max(samples);
    }
    let mut items: Vec<(String, u64)> = counts.into_iter().collect();
    items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    items.truncate(limit);
    items
}

fn parse_bus_frame_line(line: &str) -> Option<(u64, String)> {
    let pos = line.find("bus::")?;
    // macOS `sample` lines look like:
    // `    + 1691 bus::client::rooms::ui::BusUi::receive_snapshot ... (in bus) + 123 [...]`
    let prefix = &line[..pos];
    let samples = prefix
        .split_whitespace()
        .rev()
        .find_map(|token| token.parse::<u64>().ok())
        .unwrap_or(1);
    let tail = &line[pos..];
    let symbol = tail
        .split("  (in ")
        .next()
        .unwrap_or(tail)
        .split(" (in ")
        .next()
        .unwrap_or(tail)
        .trim();
    if symbol.is_empty() {
        return None;
    }
    // Strip trailing hash suffixes like `::h0123456789abcdef` if present.
    let cleaned = strip_rust_hash_suffix(symbol);
    let shortened = truncate_frame(cleaned, 96);
    Some((samples, shortened))
}

fn strip_rust_hash_suffix(symbol: &str) -> &str {
    if let Some((head, tail)) = symbol.rsplit_once("::h") {
        if tail.len() == 16 && tail.bytes().all(|b| b.is_ascii_hexdigit()) {
            return head;
        }
    }
    symbol
}

fn truncate_frame(symbol: &str, max_chars: usize) -> String {
    if symbol.chars().count() <= max_chars {
        symbol.to_owned()
    } else {
        let mut out: String = symbol.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Reads a stall dump file inside `perf_dir` safely (ignoring path traversal) and
/// extracts its top `bus::` stack frames.
pub(crate) fn read_stall_top_frames(
    perf_dir: &Path,
    file_name: &str,
    limit: usize,
) -> Vec<(String, u64)> {
    if file_name.is_empty()
        || file_name.contains('/')
        || file_name.contains('\\')
        || file_name.contains("..")
    {
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(perf_dir.join(file_name)) else {
        return Vec::new();
    };
    extract_top_bus_frames(&text, limit)
}

#[cfg(test)]
#[path = "tests/reader_test.rs"]
mod reader_test;
