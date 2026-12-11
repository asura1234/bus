use super::*;
use serde_json::json;

fn clock(ts_ms: u64) -> String {
    format!("t{}", ts_ms / 1_000)
}

fn window(role: &str, ts_s: u64, extra: serde_json::Value) -> Value {
    let mut record = json!({
        "kind": "window", "role": role, "pid": 7, "ts_ms": ts_s * 1_000,
        "cpu_pct": 10.0, "rss_mb": 90.0, "fds": 19, "threads": 9,
        "load1": 3.5, "cpus": 12, "sys_cpu_pct": 20.0, "swap_used_mb": 100.0,
    });
    for (key, value) in extra.as_object().unwrap() {
        record[key] = value.clone();
    }
    record
}

#[test]
fn quiet_records_report_no_stalls_or_slow_windows_but_still_show_peaks() {
    let records = vec![
        window("client", 100, json!({})),
        window("server", 100, json!({})),
    ];
    let text = summarize(&records, clock);
    assert!(text.contains("stalls: none"), "{text}");
    assert!(text.contains("slow windows: none"), "{text}");
    assert!(text.contains("client pid 7 peaks:"), "{text}");
    assert!(
        text.contains("fds 19 at t100"),
        "counts print as integers: {text}"
    );
    assert!(text.contains("cpu 10.0% at t100"), "{text}");
    assert!(text.contains("server pid 7 peaks:"), "{text}");
}

#[test]
fn stalls_list_loop_stage_duration_and_stack_capture() {
    let records = vec![
        json!({"kind": "stall", "state": "began", "role": "client", "ts_ms": 200_000,
               "loop": "client.ui_loop", "stage": "present", "busy_ms": 260}),
        json!({"kind": "stall", "state": "moved", "role": "client", "ts_ms": 201_000,
               "loop": "client.ui_loop", "stage": "timer", "busy_ms": 1_000}),
        json!({"kind": "stall", "state": "capture", "role": "client", "ts_ms": 202_000,
               "loop": "client.ui_loop", "stage": "timer", "busy_ms": 2_000,
               "file": "stall-x-client.txt", "ok": true}),
        json!({"kind": "stall", "state": "capture", "role": "server", "ts_ms": 203_000,
               "loop": "server.loop", "stage": "render", "busy_ms": 2_000,
               "file": "stall-y-server.txt", "ok": false}),
        json!({"kind": "stall", "state": "ended", "role": "client", "ts_ms": 205_000,
               "loop": "client.ui_loop", "stage": "present", "busy_ms": 5_100}),
    ];
    let text = summarize(&records, clock);
    assert!(
        text.contains("t200 client client.ui_loop blocked in present"),
        "{text}"
    );
    assert!(
        text.contains("t205 client client.ui_loop resumed after 5100 ms (present)"),
        "{text}"
    );
    assert!(
        text.contains("t201 client client.ui_loop still blocked, now in timer (1000 ms so far)"),
        "{text}"
    );
    assert!(
        text.contains("stacks captured after 2000 ms in timer: perf/stall-x-client.txt"),
        "{text}"
    );
    assert!(
        text.contains("t203 server server.loop stack capture after 2000 ms in render failed"),
        "{text}"
    );
    assert!(
        !text.contains("stall-y-server.txt"),
        "a failed capture points at no file: {text}"
    );
}

#[test]
fn slow_windows_name_the_slowest_metrics_with_the_system_load_at_that_time() {
    let records = vec![
        window("client", 300, json!({})),
        window(
            "client",
            301,
            json!({
                "cpu_pct": 99.5, "load1": 43.0, "sys_cpu_pct": 99.7, "watchdog_lag_max_ms": 340.0,
                "timers": {
                    "client.ui_loop": {"n": 3, "avg_ms": 800.0, "max_ms": 2400.0, "ge16ms": 1, "ge100ms": 1, "ge1s": 1},
                    "coordinator.tick": {"n": 1, "avg_ms": 120.0, "max_ms": 120.0, "ge16ms": 1, "ge100ms": 1, "ge1s": 0},
                    "client.compose": {"n": 60, "avg_ms": 1.0, "max_ms": 3.0, "ge16ms": 0, "ge100ms": 0, "ge1s": 0}
                },
                "gauges": {"client.event_queue": {"max": 40, "last": 2}}
            }),
        ),
    ];
    let text = summarize(&records, clock);
    let line = text
        .lines()
        .find(|line| line.starts_with("  t301 client"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains("cpu 99.5%"), "{line}");
    assert!(line.contains("sys 99.7%"), "{line}");
    assert!(line.contains("load 43.0/12"), "{line}");
    assert!(line.contains("lag 340ms"), "{line}");
    assert!(line.contains("client.ui_loop max 2400ms"), "{line}");
    assert!(line.contains("coordinator.tick max 120ms"), "{line}");
    assert!(
        !line.contains("client.compose"),
        "fast timers are not culprits: {line}"
    );
    assert!(line.contains("client.event_queue 40"), "{line}");
    assert!(!text.contains("  t300 client"), "{text}");
}

#[test]
fn since_filter_and_rotated_files_are_read_in_time_order() {
    let dir = crate::utils::test_temp::unique_temp_path("bus-perf-cli");
    let perf = dir.join("perf");
    std::fs::create_dir_all(&perf).unwrap();
    let line = |ts: u64| format!("{}\n", window("server", ts, json!({})));
    // An archive the log writer already gzipped, and one it has not yet.
    let gz =
        std::fs::File::create(perf.join("server.jsonl.20260101T000000.000000000Z.gz")).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(gz, flate2::Compression::default());
    std::io::Write::write_all(&mut encoder, line(7).as_bytes()).unwrap();
    encoder.finish().unwrap();
    std::fs::write(
        perf.join("server.jsonl.20260101T000001.000000000Z"),
        line(10),
    )
    .unwrap();
    std::fs::write(perf.join("server.jsonl"), line(20) + "not json\n").unwrap();
    std::fs::write(perf.join("client.jsonl"), line(5)).unwrap();

    let all = read_records(&dir, None);
    let times: Vec<_> = all
        .records
        .iter()
        .map(|r| r["ts_ms"].as_u64().unwrap())
        .collect();
    assert_eq!(times, vec![5_000, 7_000, 10_000, 20_000]);
    let recent = read_records(&dir, Some(8_000));
    assert_eq!(recent.records.len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn peaks_are_reported_per_process_when_clients_share_a_role_file() {
    let mut quiet = window("client", 100, json!({"cpu_pct": 5.0}));
    quiet["pid"] = json!(8);
    let records = vec![window("client", 100, json!({"cpu_pct": 80.0})), quiet];
    let text = summarize(&records, clock);
    let line = |pid: u64| {
        text.lines()
            .find(|line| line.starts_with(&format!("client pid {pid} peaks:")))
            .unwrap_or_else(|| panic!("{text}"))
            .to_owned()
    };
    assert!(line(7).contains("cpu 80.0%"), "{text}");
    assert!(line(8).contains("cpu 5.0%"), "{text}");
}

#[test]
fn since_argument_accepts_minutes_hours_and_rejects_garbage() {
    assert_eq!(parse_since(&[]), Ok(Some(30 * 60_000)));
    assert_eq!(
        parse_since(&["--since".into(), "90m".into()]),
        Ok(Some(90 * 60_000))
    );
    assert_eq!(
        parse_since(&["--since".into(), "2h".into()]),
        Ok(Some(2 * 3_600_000))
    );
    assert_eq!(parse_since(&["--all".into()]), Ok(None));
    assert!(parse_since(&["--since".into(), "soon".into()]).is_err());
    assert!(parse_since(&["--bogus".into()]).is_err());
}

#[test]
fn perf_reader_subprocess() {
    if std::env::var_os("BUS_PERF_READER_PROBE").is_none() {
        return;
    }
    let args = if std::env::var_os("BUS_PERF_READER_RECENT").is_some() {
        vec!["perf".into(), "--since".into(), "30m".into()]
    } else {
        vec!["perf".into(), "--all".into()]
    };
    crate::cli::run(&args).unwrap();
}

#[test]
fn perf_reader_does_not_wait_for_the_session_registry_writer() {
    use crate::messaging::storage::{io, sessions::LocalSessionRegistry};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    let home = crate::utils::test_temp::unique_temp_path("perf-reader-lock");
    let base = home.join(".local/share/bus");
    let registry = LocalSessionRegistry::new(base.clone());
    let session = registry.create().unwrap();
    std::fs::create_dir_all(session.root.join("perf")).unwrap();
    let lease = io::lock(&base.join("session-registry.lock")).unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "cli::perf::tests::perf_reader_subprocess",
            "--nocapture",
        ])
        .env("HOME", &home)
        .env("BUS_PERF_READER_PROBE", "1")
        .env_remove("BUS_DATA_DIR")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    drop(lease);
    std::fs::remove_dir_all(home).unwrap();
    assert!(
        status.is_some_and(|status| status.success()),
        "bus perf must read evidence without waiting for session-registry.lock; status={status:?}"
    );
}

#[test]
fn perf_reader_preserves_plain_archives_beside_finished_gzip_copies() {
    let dir = crate::utils::test_temp::unique_temp_path("perf-reader-read-only");
    let perf = dir.join("perf");
    std::fs::create_dir_all(&perf).unwrap();
    let plain = perf.join("client.jsonl.20260101T000000.000000000Z");
    let compressed = perf.join("client.jsonl.20260101T000000.000000000Z.gz");
    let contents = format!("{}\n", window("client", 100, json!({})));
    std::fs::write(&plain, &contents).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(
        std::fs::File::create(compressed).unwrap(),
        flate2::Compression::default(),
    );
    std::io::Write::write_all(&mut encoder, contents.as_bytes()).unwrap();
    encoder.finish().unwrap();
    let records = read_records(&dir, None);
    let retained_plain = std::fs::read_to_string(&plain).ok();
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        records.records.len(),
        1,
        "finished compression is read once"
    );
    assert_eq!(
        retained_plain.as_deref(),
        Some(contents.as_str()),
        "a files-only perf reader must leave archive maintenance to the writer"
    );
}

#[test]
fn recent_query_does_not_open_many_expired_indexed_archives() {
    let dir = crate::utils::test_temp::unique_temp_path("perf-index-scan");
    let perf = dir.join("perf");
    std::fs::create_dir_all(&perf).unwrap();
    for n in 1..=64 {
        let path = perf.join(format!("client.jsonl.{n}.gz"));
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut encoder, b"{\"ts_ms\":1000}\n").unwrap();
        let gzip = encoder.finish().unwrap();
        std::fs::write(&path, &gzip).unwrap();
        std::fs::write(
            perf.join(format!("client.jsonl.{n}.index.json")),
            serde_json::to_vec(&json!({
                "version": 1, "first_ts_ms": 1000, "last_ts_ms": 1000,
                "records": 1, "invalid": 0, "plain_bytes": 15,
                "gzip_bytes": gzip.len(),
            }))
            .unwrap(),
        )
        .unwrap();
    }
    std::fs::write(perf.join("client.jsonl"), b"{\"ts_ms\":2000}\n").unwrap();
    let mut archive_opens = 0;
    let records = reader::read_records_with(&dir, Some(2000), |path| {
        if path.extension().is_some_and(|ext| ext == "gz") {
            archive_opens += 1;
        }
        reader::open(path)
    });
    assert_eq!(records.records.len(), 1);
    assert_eq!(records.stats.archives_skipped, 64);
    assert_eq!(records.stats.files_read, 1);
    assert_eq!(records.stats.records_skipped, 64);
    assert_eq!(read_records(&dir, None).records.len(), 65);
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        archive_opens, 0,
        "expired archives must be skipped before decompression"
    );
}

#[test]
fn perf_scan_falls_back_for_legacy_or_bad_indexes_and_keeps_cutoff_boundary() {
    let dir = crate::utils::test_temp::unique_temp_path("perf-scan-boundary");
    let perf = dir.join("perf");
    std::fs::create_dir_all(&perf).unwrap();
    // These filenames and mtimes are old; neither is a timestamp bound.
    for (n, ts) in [(1, 3000), (2, 2000), (3, 4000), (4, 5000)] {
        let path = perf.join(format!("client.jsonl.{n}"));
        std::fs::write(&path, format!("{{\"ts_ms\":{ts}}}\n")).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(std::time::UNIX_EPOCH))
            .unwrap();
        if n == 2 {
            let source = std::fs::read(&path).unwrap();
            let mut encoder =
                flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            std::io::Write::write_all(&mut encoder, &source).unwrap();
            let gzip = encoder.finish().unwrap();
            std::fs::write(perf.join("client.jsonl.2.gz"), &gzip).unwrap();
            std::fs::write(perf.join("client.jsonl.2.index.json"), serde_json::to_vec(&json!({
                "version": 1, "first_ts_ms": 2000, "last_ts_ms": 2000,
                "records": 1, "invalid": 0, "plain_bytes": source.len(), "gzip_bytes": gzip.len(),
            })).unwrap()).unwrap();
            std::fs::remove_file(&path).unwrap();
        } else if n == 3 {
            std::fs::write(perf.join("client.jsonl.3.index.json"), b"broken").unwrap();
        } else if n == 4 {
            // A stale sidecar must not hide this longer archive.
            std::fs::write(
                perf.join("client.jsonl.4.index.json"),
                serde_json::to_vec(&json!({
                    "version": 1, "first_ts_ms": 1, "last_ts_ms": 1,
                    "records": 1, "invalid": 0, "plain_bytes": 1, "gzip_bytes": 1,
                }))
                .unwrap(),
            )
            .unwrap();
        }
    }
    let scan = read_records(&dir, Some(2000));
    assert_eq!(
        scan.records.iter().map(ts).collect::<Vec<_>>(),
        [2000, 3000, 4000, 5000]
    );
    assert_eq!(scan.stats.files_read, 4);
    assert_eq!(scan.stats.archives_skipped, 0);
    assert_eq!(scan.stats.invalid, 0);
    let all = read_records(&dir, None);
    assert_eq!(all.records.len(), 4);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn perf_scan_streams_past_invalid_lines_and_counts_excluded_records() {
    let dir = crate::utils::test_temp::unique_temp_path("perf-scan-invalid");
    let perf = dir.join("perf");
    std::fs::create_dir_all(&perf).unwrap();
    std::fs::write(perf.join("client.jsonl"),
        b"{\"ts_ms\":1,\"ignored\":{\"nested\":[1,2,3]}}\nnot json\n\xff\n{\"kind\":\"window\"}\n{\"ts_ms\":2000}\n{\"ts_ms\":3,\"broken\":}\n",
    ).unwrap();
    std::fs::write(perf.join("server.jsonl.1.gz"), b"broken gzip").unwrap();
    let scan = read_records(&dir, Some(2000));
    assert_eq!(scan.records, [json!({"ts_ms":2000})]);
    assert_eq!(scan.stats.files_read, 2);
    assert_eq!(scan.stats.records_read, 2);
    assert_eq!(scan.stats.records_skipped, 1);
    assert_eq!(scan.stats.invalid, 4);
    assert_eq!(scan.stats.unreadable, 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(unix)]
#[test]
fn perf_prints_and_flushes_root_and_window_before_opening_a_blocked_archive() {
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::Duration;
    let dir = crate::utils::test_temp::unique_temp_path("perf-immediate-header");
    let perf = dir.join("herdr-config/sessions/bus/perf");
    std::fs::create_dir_all(&perf).unwrap();
    let fifo = perf.join("client.jsonl.1");
    let name = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "cli::perf::tests::perf_reader_subprocess",
            "--nocapture",
        ])
        .env("BUS_DATA_DIR", &dir)
        .env("BUS_PERF_READER_PROBE", "1")
        // Serial libtest prefixes the first stdout line with the test name.
        .env("RUST_TEST_THREADS", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains("perf: ") {
                let _ = send.send(line);
                break;
            }
        }
    });
    let line = receive.recv_timeout(Duration::from_secs(5));
    // The child remains blocked on this scratch FIFO. Always reap it.
    child.kill().unwrap();
    child.wait().unwrap();
    reader.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    let line = line.expect("selected path/window must be flushed before archive I/O");
    assert!(line.contains(&perf.display().to_string()), "{line}");
    assert!(line.contains("all records"), "{line}");
}

#[test]
fn perf_subcommands_parse_and_format_summary_input_and_stalls_with_frames() {
    assert_eq!(
        parse_args(&["summary".into()]),
        Ok(PerfInvocation {
            mode: PerfMode::Summary,
            since_ms: Some(15 * 60_000),
        })
    );
    assert_eq!(
        parse_args(&["input".into(), "--since".into(), "5m".into()]),
        Ok(PerfInvocation {
            mode: PerfMode::Input,
            since_ms: Some(5 * 60_000),
        })
    );
    assert_eq!(
        parse_args(&["stalls".into(), "--all".into()]),
        Ok(PerfInvocation {
            mode: PerfMode::Stalls,
            since_ms: None,
        })
    );

    let dir = crate::utils::test_temp::unique_temp_path("perf-subcmd-format");
    let perf = dir.join("perf");
    std::fs::create_dir_all(&perf).unwrap();
    std::fs::write(
        perf.join("stall-test-client.txt"),
        "  + 912 bus::client::rooms::ui::BusUi::receive_snapshot::h0123456789abcdef  (in bus) + 10\n",
    )
    .unwrap();

    let mut buckets = vec![0u64; crate::utils::perf::histogram::BUCKET_COUNT];
    buckets[2] = 18; // 2..4ms
    buckets[10] = 2; // 75..100ms
    let records = vec![
        json!({
            "kind": "run_start", "ts_ms": 100_000, "role": "client", "pid": 7,
            "profile": "debug", "build_sha": "abcdef012345", "version": "0.9.0"
        }),
        window(
            "client",
            101,
            json!({
                "cpu_pct": 85.0,
                "timers": {
                    "client.input.e2e_ms": {
                        "n": 20, "avg_ms": 12.0, "max_ms": 95.0,
                        "ge16ms": 2, "ge100ms": 0, "ge1s": 0, "buckets": buckets
                    },
                    "client.receive_snapshot": {
                        "n": 3, "avg_ms": 180.0, "max_ms": 400.0,
                        "ge16ms": 3, "ge100ms": 2, "ge1s": 0
                    }
                },
                "thread_cpu": [
                    {"id": 1, "name": "main", "cpu_pct": 42.0},
                    {"id": 2, "name": "bus-coordinator", "cpu_pct": 38.0}
                ]
            }),
        ),
        window(
            "server",
            101,
            json!({
                "cpu_pct": 160.0,
                "thread_cpu": [
                    {"id": 10, "name": "tokio-rt-worker", "cpu_pct": 70.0},
                    {"id": 11, "name": "tokio-rt-worker", "cpu_pct": 65.0},
                    {"id": 12, "name": "bus-pty-1", "cpu_pct": 2.0}
                ]
            }),
        ),
        json!({
            "kind": "stall", "state": "ended", "role": "client", "ts_ms": 101_500,
            "loop": "client.ui_loop", "stage": "receive_snapshot", "busy_ms": 420
        }),
        json!({
            "kind": "stall", "state": "capture", "role": "client", "ts_ms": 101_600,
            "loop": "client.ui_loop", "stage": "receive_snapshot", "busy_ms": 1200,
            "file": "stall-test-client.txt", "ok": true
        }),
        json!({
            "kind": "slow_input", "role": "client", "ts_ms": 102_000,
            "e2e_ms": 95.0, "queue_ms": 80.0, "handle_ms": 1.0, "compose_ms": 10.0,
            "present_ms": 1.0, "output_ms": 3.0, "cause": "ui_loop_blocked",
            "last_slow_ui_stage": "receive_snapshot", "last_slow_ui_ms": 420.0,
            "watchdog_lag_ms": 4.0, "load1": 3.5, "profile": "debug"
        }),
    ];

    let summary = crate::utils::perf::summary::summarize_records(&records, Some(&perf));
    let summary_text = format_summary(&summary);
    assert!(
        summary_text.contains("profile=debug [WARN: debug build]"),
        "{summary_text}"
    );
    assert!(
        summary_text.contains("interactive latency (n=20):"),
        "{summary_text}"
    );
    assert!(summary_text.contains("ui_loop_blocked=1"), "{summary_text}");
    assert!(
        summary_text.contains("client.receive_snapshot"),
        "{summary_text}"
    );
    assert!(summary_text.contains("tokio-rt-worker"), "{summary_text}");
    assert!(
        summary_text.contains("135.0%"),
        "tokio worker threads should sum: {summary_text}"
    );

    let input_text = format_input(&summary, clock);
    assert!(
        input_text.contains("e2e=95.0ms cause=ui_loop_blocked"),
        "{input_text}"
    );
    assert!(
        input_text.contains("ui_stage=receive_snapshot(420ms)"),
        "{input_text}"
    );

    let stalls_text = format_stalls(&summary);
    assert!(
        stalls_text.contains("client.ui_loop stage=receive_snapshot count=1"),
        "{stalls_text}"
    );
    assert!(
        stalls_text.contains("bus::client::rooms::ui::BusUi::receive_snapshot"),
        "{stalls_text}"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn summary_handles_ongoing_stalls_mixed_buckets_budgets_and_prior_run_start() {
    let mut b_fast = vec![0u64; crate::utils::perf::histogram::BUCKET_COUNT];
    b_fast[0] = 1; // <1ms
    let mut b_slow = vec![0u64; crate::utils::perf::histogram::BUCKET_COUNT];
    b_slow[9] = 4; // 50..75ms
    let records = vec![
        window(
            "client",
            100,
            json!({
                "window_ms": 10_000.0,
                "timers": {
                    "client.fast_subms": {"n": 1000, "total_us": 90_000, "avg_ms": 0.0, "max_ms": 0.1, "ge16ms": 0, "ge100ms": 0, "ge1s": 0},
                    "client.mixed": {"n": 100, "total_us": 10_000_000, "avg_ms": 100.0, "max_ms": 120.0, "ge16ms": 100, "ge100ms": 100, "ge1s": 0},
                    "client.input.e2e_ms": {"n": 4, "total_us": 240_000, "avg_ms": 60.0, "max_ms": 62.0, "ge16ms": 4, "ge100ms": 0, "ge1s": 0, "buckets": b_slow}
                }
            }),
        ),
        window(
            "client",
            110,
            json!({
                "window_ms": 10_000.0,
                "timers": {
                    "client.mixed": {"n": 1, "total_us": 800, "avg_ms": 0.8, "max_ms": 0.8, "ge16ms": 0, "ge100ms": 0, "ge1s": 0, "buckets": b_fast}
                }
            }),
        ),
        window(
            "server",
            100,
            json!({
                "window_ms": 10_000.0,
                "timers": {
                    "server.busy": {"n": 20, "total_us": 4_000_000, "avg_ms": 200.0, "max_ms": 220.0, "ge16ms": 20, "ge100ms": 20, "ge1s": 0}
                }
            }),
        ),
        json!({"kind": "stall", "state": "began", "role": "client", "pid": 7, "ts_ms": 100_000, "stall_id": 1, "loop": "client.ui_loop", "stage": "timer", "busy_ms": 300}),
        json!({"kind": "stall", "state": "ended", "role": "client", "pid": 7, "ts_ms": 100_550, "stall_id": 1, "loop": "client.ui_loop", "stage": "timer", "busy_ms": 550}),
        json!({"kind": "stall", "state": "began", "role": "client", "pid": 7, "ts_ms": 101_000, "stall_id": 2, "loop": "client.ui_loop", "stage": "timer", "busy_ms": 900}),
        json!({"kind": "slow_input", "role": "client", "pid": 7, "ts_ms": 100_100, "e2e_ms": 60.0, "queue_ms": 50.0, "handle_ms": 1.0, "compose_ms": 5.0, "present_ms": 1.0, "output_ms": 3.0, "cause": "ui_loop_blocked"}),
    ];
    let mut priors = std::collections::BTreeMap::new();
    priors.insert(
        ("client".to_owned(), 7),
        json!({"kind": "run_start", "ts_ms": 1_000, "role": "client", "pid": 7, "profile": "debug", "build_sha": "12345678abcd", "version": "0.9.0"}),
    );
    let summary =
        crate::utils::perf::summary::summarize_records_with_priors(&records, &priors, None);
    assert_eq!(summary.profile.as_deref(), Some("debug"));
    assert_eq!(summary.build_sha.as_deref(), Some("12345678abcd"));
    // Ongoing stall counted alongside completed stall with observed 900ms max.
    assert_eq!(summary.total_stalls, 2);
    assert_eq!(summary.stalls[0].count, 2);
    assert_eq!(summary.stalls[0].ongoing_count, 1);
    assert_eq!(summary.stalls[0].max_ms, 900);
    // Mixed bucket/legacy timer suppresses misleading percentile.
    let mixed = summary
        .top_timers
        .iter()
        .find(|t| t.name == "client.mixed")
        .unwrap();
    assert_eq!(mixed.count, 101);
    assert_eq!(mixed.p95_ms, None);
    // Sub-ms timer retains total_us budget (90ms / 20s = 4.5 ms/s).
    let subms = summary
        .top_timers
        .iter()
        .find(|t| t.name == "client.fast_subms")
        .unwrap();
    assert!((subms.ms_per_sec - 4.5).abs() < 0.1, "{subms:?}");
    // Slow keystrokes count comes from >=50ms histogram buckets (4), not sampled events (1).
    assert_eq!(summary.input.slow_input_count, 4);
    assert_eq!(summary.input.slow_input_sampled_count, 1);
}
