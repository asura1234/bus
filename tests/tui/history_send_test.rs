//! Collect the actual terminal frames during Enter, before the driver settles.
use super::{parse, run_dir, scratch_bus, session_dir, session_name, tui_raw, Session};

#[test]
fn sending_preserves_visible_history_in_every_terminal_frame() {
    const SIZE: &str = "147x48";
    const HISTORY: &str = "History visible before Enter";
    const MESSAGE: &str = "Second message sent from the composer";

    let session = Session::hold(session_name("hsend"));
    let runs = run_dir();
    let (code, started) = parse(tui_raw(
        &session.0,
        &["start", "--size", SIZE, "--run-dir", runs.to_str().unwrap()],
        &[],
    ));
    assert_eq!(code, 0, "start failed: {started}");
    let capture = std::path::Path::new(started["run_dir"].as_str().unwrap());
    let raw = capture.join("pty.raw");
    session.ok(&["wait", "--text", "# bus"]);

    let work = session_dir(&session.0).join("work");
    let (code, added) = parse(scratch_bus(
        &session,
        &[
            "agent",
            "add",
            "--room",
            "bus",
            "--name",
            "worker",
            "--provider",
            "codex",
            "--pwd",
            work.to_str().unwrap(),
            "--consent-hooks",
        ],
    ));
    assert_eq!(code, 0, "add fake worker failed: {added}");
    session.ok(&[
        "wait",
        "--state",
        "agents.*.status == idle",
        "--timeout",
        "20s",
    ]);
    session.ok(&["click", "--hit", "recipients"]);
    session.ok(&["click", "--hit", "recipient:worker"]);
    session.ok(&["press", "esc"]);
    session.ok(&["type", HISTORY]);
    session.ok(&["press", "enter"]);
    session.ok(&[
        "wait",
        "--text",
        &format!("fake reply: {HISTORY}"),
        "--timeout",
        "20s",
    ]);
    session.ok(&[
        "wait",
        "--state",
        "agents.*.status == idle",
        "--timeout",
        "20s",
    ]);
    session.ok(&["type", MESSAGE]);
    session.ok(&["wait", "--text", HISTORY, "--rows", "4-37"]);

    session.ok(&[
        "screenshot",
        "--out",
        capture.join("before-enter.png").to_str().unwrap(),
    ]);
    let before_enter = raw.metadata().unwrap().len().to_string();
    session.ok(&["press", "enter"]);
    session.ok(&[
        "wait",
        "--text",
        &format!("fake reply: {MESSAGE}"),
        "--timeout",
        "20s",
    ]);

    session.ok(&[
        "screenshot",
        "--out",
        capture.join("after-reply.png").to_str().unwrap(),
    ]);
    let output = super::bus(&session.0)
        .args(["--dev", "tui", "__inspect-frames", "--raw"])
        .arg(&raw)
        .args(["--size", SIZE, "--after-byte", &before_enter])
        .arg("--first-screenshot")
        .arg(capture.join("first-frame-after-enter.png"))
        .output()
        .unwrap();
    let (code, inspected) = parse(output);
    assert_eq!(code, 0, "replay failed: {inspected}");
    std::fs::write(capture.join("send-frames.json"), inspected.to_string()).unwrap();
    let frames = inspected["frames"].as_array().unwrap();
    assert!(
        !frames.is_empty(),
        "no terminal frames replayed from {raw:?}"
    );
    for (index, frame) in frames.iter().enumerate() {
        assert!(
            frame
                .as_str()
                .unwrap()
                .lines()
                .skip(4)
                .take(34)
                .any(|row| row.contains(HISTORY)),
            "history missing in frame {} of {} after Enter; capture: {raw:?}\n{}",
            index + 1,
            frames.len(),
            frame.as_str().unwrap()
        );
    }
}
