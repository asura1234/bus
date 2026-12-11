use super::*;

#[test]
fn codex_0_166_shortcuts_footer_is_outside_the_empty_or_typed_composer() {
    let captured =
        include_str!("../../../../../tests/fixtures/codex-startup/empty-footer-0.166.txt");
    assert_eq!(
        observe(AgentKind::Codex, captured, "next"),
        InputObservation::Empty
    );
    let shortcuts = captured.lines().last().unwrap();
    let compact = format!("› Ask Codex to do anything\n{shortcuts}\n");
    assert_eq!(input(AgentKind::Codex, &compact).as_deref(), Some(""));

    let draft = "first line\n← for agents · ? for shortcuts\nlast line";
    let frame = compact.replace("Ask Codex to do anything", draft);
    assert_eq!(input(AgentKind::Codex, &frame).as_deref(), Some(draft));
}

#[test]
fn claude_completed_mixed_caption_read_accepts_a_collapsed_text_chip() {
    let expected = format!(
        "[Bus message 5 from you]\nfrom bus\nDialog screenshot: /tmp/a.png\n\"/tmp/b.jpg\"\n{}",
        (0..100)
            .map(|index| format!("Controlled filler line {index}: ignore this timing fixture."))
            .collect::<Vec<_>>()
            .join("\n")
    );
    // The caption PNG read fails, retaining its full line; the quoted JPEG
    // succeeds. Removing only the JPEG leaves 103 text lines, or 102 newlines.
    let complete = "────────────────\n❯ [Image #1][Pasted text #2 +102 lines]\n────────────────";
    assert!(paste_ready(AgentKind::Claude, complete, &expected));
    assert_eq!(
        observe(AgentKind::Claude, complete, &expected),
        InputObservation::Pending
    );
    // The other distribution reads the caption image and retains the failed
    // standalone JPEG as one additional line, for 104 text lines.
    let frame = |body: &str| format!("────────────────\n❯ {body}\n────────────────");
    let other = frame("[Image #1][Pasted text #2 +103 lines]");
    assert!(paste_ready(AgentKind::Claude, &other, &expected));
    assert_eq!(
        observe(AgentKind::Claude, &other, &expected),
        InputObservation::Pending
    );
    for body in [
        "[Image #1][Pasted text #2 +101 lines]",
        "[Image #1][Pasted text #2 +104 lines]",
        "[Image #1][Image #2][Image #3][Pasted text #2 +102 lines]",
    ] {
        assert!(
            !paste_ready(AgentKind::Claude, &frame(body), &expected),
            "{body}"
        );
    }
}

#[test]
fn claude_mixed_caption_reads_keep_each_caption_line_once() {
    let expected = format!(
        "[Bus message 5 from you]\nfrom bus\nFirst screenshot: /tmp/a.png\nSecond screenshot: /tmp/b.png\n{}",
        (0..100)
            .map(|index| format!("Controlled filler line {index}: ignore this timing fixture."))
            .collect::<Vec<_>>()
            .join("\n")
    );
    let frame = |body: &str| format!("────────────────\n❯ {body}\n────────────────");
    // One image succeeds and one fails. Both captions remain among exactly
    // 104 text lines regardless of which read failed.
    let complete = frame("[Image #1][Pasted text #2 +103 lines]");
    assert!(paste_ready(AgentKind::Claude, &complete, &expected));
    assert_eq!(
        observe(AgentKind::Claude, &complete, &expected),
        InputObservation::Pending
    );
    for body in [
        "[Image #1][Pasted text #2 +102 lines]",
        "[Image #1][Pasted text #2 +104 lines]",
        "[Image #1][Image #2][Image #3][Pasted text #2 +103 lines]",
    ] {
        assert!(
            !paste_ready(AgentKind::Claude, &frame(body), &expected),
            "{body}"
        );
    }
}

#[test]
fn claude_completed_mixed_image_read_accepts_a_collapsed_text_chip() {
    let expected = format!(
        "[Bus message 5 from you]\nfrom bus\n\"/tmp/a.png\"\n\"/tmp/b.jpg\"\n{}",
        (0..100)
            .map(|index| format!("Controlled filler line {index}: ignore this timing fixture."))
            .collect::<Vec<_>>()
            .join("\n")
    );
    // Real Claude 2.1.316 renders one successful image and a failed path
    // hidden with the 102 non-image text lines in this one atomic paste.
    let frame = |body: &str| format!("────────────────\n❯ {body}\n────────────────");
    let complete = frame("[Image #1][Pasted text #2 +102 lines]");
    assert!(paste_ready(AgentKind::Claude, &complete, &expected));
    assert_eq!(
        observe(AgentKind::Claude, &complete, &expected),
        InputObservation::Pending
    );
    for body in [
        "[Image #1][Pasted text #2 +101 lines]",
        "[Image #1][Pasted text #2 +103 lines]",
        "[Pasted text #2 +102 lines]",
    ] {
        assert!(
            !paste_ready(AgentKind::Claude, &frame(body), &expected),
            "{body}"
        );
    }
}

#[test]
fn claude_image_registration_waits_for_all_chips_and_allows_failed_read_text() {
    let expected = "from bus\n\"/tmp/a.png\"\n\"/tmp/b.jpg\"";
    let frame = |body: &str| format!("────────────────\n❯ {body}\n────────────────");
    assert!(!paste_ready(AgentKind::Claude, &frame(""), expected));
    assert!(!paste_ready(
        AgentKind::Claude,
        &frame("[Image #7]from bus"),
        expected
    ));
    assert!(paste_ready(
        AgentKind::Claude,
        &frame("[Image #7][Image #8]from bus"),
        expected
    ));
    assert!(paste_ready(AgentKind::Claude, &frame(expected), expected));
    // Image registration does not depend on reading back an offscreen brief.
    assert!(paste_ready(
        AgentKind::Claude,
        &frame("[Image #7][Image #8]clipped suffix"),
        expected
    ));
    assert!(!paste_ready(AgentKind::Claude, &frame(""), "ordinary text"));
    assert!(paste_ready(
        AgentKind::Claude,
        &frame("ordinary text"),
        "ordinary text"
    ));
}

#[test]
fn claude_image_registration_accepts_a_chip_with_a_failed_literal_image_path() {
    let expected = "from bus\n\"/tmp/a.png\"\n\"/tmp/b.jpg\"";
    let frame = |body: &str| format!("────────────────\n❯ {body}\n────────────────");
    assert!(paste_ready(
        AgentKind::Claude,
        &frame("[Image #7]from bus\n\"/tmp/b.jpg\""),
        expected
    ));
    assert_eq!(
        observe(
            AgentKind::Claude,
            &frame("[Image #7]from bus\n\"/tmp/b.jpg\""),
            expected
        ),
        InputObservation::Pending
    );
    for body in [
        "[Image #7]from bus\n\"/tmp/foreign.jpg\"",
        "[Image #7]from bus\n\"/tmp/b.jpg\"\n\"/tmp/b.jpg\"",
        "[Image #7]\"/tmp/b.jpg\"",
    ] {
        assert!(
            !paste_ready(AgentKind::Claude, &frame(body), expected),
            "{body}"
        );
    }
}

#[test]
fn claude_image_registration_waits_for_crlf_image_paths() {
    let expected = "from bus\r\n\"/tmp/a.png\"\r\n";
    let frame = |body: &str| format!("────────────────\n❯ {body}\n────────────────");
    assert!(!paste_ready(AgentKind::Claude, &frame(""), expected));
    assert!(paste_ready(
        AgentKind::Claude,
        &frame("[Image #7]from bus"),
        expected
    ));
}

fn codex_review_inspector(
    directory: std::path::PathBuf,
) -> Box<dyn crate::terminal::runtime::SubmissionInspector> {
    Box::new(preserving_observer(
        AgentKind::Codex,
        include_str!("../../../../../tests/fixtures/codex-composer/review-reply.txt").into(),
        directory,
        vec![
            bytes::Bytes::from_static(b"\x13"),
            bytes::Bytes::from_static(b"\x07"),
            bytes::Bytes::from_static(b"\x7f"),
        ],
    ))
}

#[tokio::test]
async fn codex_clipped_review_reply_submits_once_and_releases_next_delivery() {
    crate::terminal::runtime::codex_clipped_composer::submits_once_and_releases_next_delivery(
        codex_review_inspector,
    )
    .await;
}

#[tokio::test]
async fn codex_clipped_reply_submits_once_and_restores_existing_developer_draft() {
    crate::terminal::runtime::codex_clipped_composer::existing_draft::submits_once_and_restores_existing_developer_draft(
        codex_review_inspector,
    )
    .await;
}

#[test]
fn codex_wrapped_editor_marker_requires_the_exact_terminal_token() {
    const MARKER: &str = "__BUS_DRAFT_END_15173-18e4226e01abcbb8-0__";
    const WRAPPED: &str = "__BUS_DRAFT_END_15173-\n  18e4226e01abcbb8-0__";
    let frame =
        include_str!("../../../../../tests/fixtures/codex-composer/verified-marker-wrapped.txt");
    let inspector = codex_review_inspector(std::path::PathBuf::new());
    // Bind this assertion to the independently captured native Verify reply,
    // not a marker or line break generated by the matcher under test.
    assert_eq!(MARKER.len(), 42);
    assert!(frame.contains(WRAPPED));
    assert!(!frame.contains(MARKER));
    assert!(!inspector.restoration_marker_visible(
        &frame.replace("18e4226e01abcbb8", "08e4226e01abcbb8"),
        MARKER,
    ));
    assert!(!inspector.restoration_marker_visible(
        &frame.replace(
            "18e4226e01abcbb8-0__",
            "18e4226e01abcbb8-0__ developer edit"
        ),
        MARKER,
    ));
    assert!(!inspector.restoration_marker_visible(
        &frame.replace(
            "18e4226e01abcbb8-0__",
            "18e4226e01abcbb8-0__\n  developer edit"
        ),
        MARKER,
    ));
    assert!(
        inspector.restoration_marker_visible(frame, MARKER),
        "the exact native acknowledgment remains terminal across Codex's captured wrap"
    );
}

#[test]
fn kimi_accepts_the_current_framed_composer_while_idle_or_working() {
    let frame = "╭────────────────────╮\n│ >                │\n╰────────────────────╯\nK2.8 Preview thinking: max";
    assert_eq!(
        observe(AgentKind::Kimi, frame, "Bus task"),
        crate::terminal::runtime::InputObservation::Empty
    );
    let draft = "╭────────────────────╮\n│ > Bus task       │\n╰────────────────────╯\nK2.8 Preview thinking: max";
    assert_eq!(
        observe(AgentKind::Kimi, draft, "Bus task"),
        crate::terminal::runtime::InputObservation::Pending
    );
    assert_eq!(
        observe(AgentKind::Kimi, draft, "Other task"),
        crate::terminal::runtime::InputObservation::Unavailable
    );
    let busy = format!("⠋ Working…\n{frame}");
    assert_eq!(
        observe(AgentKind::Kimi, &busy, "Bus task"),
        crate::terminal::runtime::InputObservation::Empty
    );
    let busy_draft = format!("⠋ Working…\n{draft}");
    assert_eq!(
        observe(AgentKind::Kimi, &busy_draft, "Bus task"),
        InputObservation::Pending
    );
    assert_eq!(
        observe(AgentKind::Kimi, &busy_draft, "foreign task"),
        InputObservation::Unavailable
    );
    let historical = format!("The earlier turn said Working… in its answer\n{frame}");
    assert_eq!(
        observe(AgentKind::Kimi, &historical, "Bus task"),
        crate::terminal::runtime::InputObservation::Empty
    );
    let moon = format!("🌕\n{frame}");
    assert_eq!(
        observe(AgentKind::Kimi, &moon, "Bus task"),
        crate::terminal::runtime::InputObservation::Empty
    );
}

#[test]
fn kimi_multiline_paste_with_soft_wrapped_words_keeps_exact_bus_ownership() {
    let frame = "╭──────────────────────────────╮\n│ > Bus message 1              │\n│   Please answer with YOUR    │\n│   ANSWER.                    │\n╰──────────────────────────────╯\nAsk When Needed";
    assert_eq!(
        observe(
            AgentKind::Kimi,
            frame,
            "Bus message 1\nPlease answer with YOUR ANSWER."
        ),
        InputObservation::Pending,
    );
    assert_eq!(
        observe(
            AgentKind::Kimi,
            frame,
            "Bus message 1\nPlease answer with DIFFERENT ANSWER."
        ),
        InputObservation::Unavailable,
    );
}

#[test]
fn kimi_clipped_frame_cannot_attest_an_unseen_prefix() {
    // Captured from Kimi 2.4.0 in a 53-column scratch Bus pane.
    let frame = "╭─────────────────── ↑ 14 more ───────────────────╮\n│ > turn after assignment so the worker reply     │\n│   wakes you. When its captured reply            │\n│   arrives, inspect the assignment status and    │\n│   answer this developer message once with       │\n│   R1_ORCH_CONFIRMED and the worker result.      │\n│   Do not use a waiting-on-you tag or contact    │\n│   anything outside this scratch Bus.            │\n╰─────────────────────────────────────────────────╯\nAsk When Needed";
    let visible_suffix = "turn after assignment so the worker reply wakes you. When its captured reply arrives, inspect the assignment status and answer this developer message once with R1_ORCH_CONFIRMED and the worker result. Do not use a waiting-on-you tag or contact anything outside this scratch Bus.";
    for prefix in ["Bus message that was pasted. ", "Unrelated edited draft. "] {
        assert_eq!(
            observe(AgentKind::Kimi, frame, &format!("{prefix}{visible_suffix}")),
            InputObservation::Unavailable
        );
    }
}

#[test]
fn kimi_clipped_blank_frame_is_not_an_empty_composer() {
    let frame = "╭──────────── ↑ 14 more ─────────────╮\n│ >                                  │\n╰────────────────────────────────────╯\nAsk When Needed";
    assert_eq!(
        observe(AgentKind::Kimi, frame, "new Bus task"),
        InputObservation::Unavailable
    );
}

#[test]
fn kimi_submission_allows_new_completion_menu_but_rejects_an_approval() {
    use crate::terminal::runtime::SubmissionInspector;
    let inspector = preserving_observer(
        AgentKind::Kimi,
        "/new".into(),
        std::path::PathBuf::new(),
        vec![],
    );
    let before = "╭─────────────────────────────────────────────────╮\n│ > /new                                          │\n╰─────────────────────────────────────────────────╯\nAsk When Needed";
    let menu = "╭─────────────────────────────────────────────────╮\n│ > /new                                          │\n╰─────────────────────────────────────────────────╯\n│   → new         Start a fresh session in        │\n│                 the current workspace           │\nAsk When Needed";
    assert!(inspector.submission_available(before));
    assert!(
        inspector.submission_available(menu),
        "the native /new completion must remain submittable"
    );
    let approval = include_str!("../../../../../tests/fixtures/kimi-steer/approval.txt");
    assert!(!inspector.submission_available(&format!("{menu}\n{approval}")));
}

#[tokio::test]
async fn kimi_editor_never_touches_a_clipped_foreign_draft() {
    use bytes::Bytes;
    use std::time::Duration;
    let directory = crate::utils::test_temp::unique_temp_path("kimi-foreign-draft");
    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(53, 24, 16);
    let frame = "╭──────────── ↑ 14 more ─────────────╮\n│ >                                  │\n╰────────────────────────────────────╯\nAsk When Needed";
    runtime
        .test_process_pty_bytes(format!("\x1b[2J\x1b[H{}", frame.replace('\n', "\r\n")).as_bytes());
    let completion = runtime
        .queue_observed_input_with_inspector(
            Bytes::from_static(b"new Bus task"),
            Bytes::from_static(b"\r"),
            vec![Bytes::from_static(b"\x01")],
            Duration::ZERO,
            None,
            Box::new(preserving_observer(
                AgentKind::Kimi,
                "new Bus task".into(),
                directory.clone(),
                vec![
                    Bytes::from_static(b"\x13"),
                    Bytes::from_static(b"\x07"),
                    Bytes::from_static(b"\x7f"),
                ],
            )),
        )
        .unwrap();
    assert!(completion
        .recv_timeout(Duration::from_secs(8))
        .unwrap()
        .is_err());
    assert!(writes.try_recv().is_err(), "foreign input received a key");
    assert!(!directory.exists());
}

#[tokio::test]
async fn grok_login_heading_above_composer_padding_receives_no_input() {
    use std::time::{Duration, Instant};

    let empty = include_str!("../../../../../tests/fixtures/grok-composer/empty.txt");
    for (heading, gap) in [
        ("Log in to Grok", 0),
        ("Log in to Grok", 13),
        ("Login with Grok", 13),
    ] {
        let screen = format!("{heading}\n{}{empty}", "\n".repeat(gap));
        let (runtime, mut writes) =
            crate::terminal::TerminalRuntime::test_with_channel_capacity(100, 30, 16);
        runtime.test_process_pty_bytes(
            format!("\x1b[2J\x1b[H{}", screen.replace('\n', "\r\n")).as_bytes(),
        );
        let completion = runtime
            .queue_observed_input_with_inspector(
                bytes::Bytes::from_static(b"from bus"),
                bytes::Bytes::from_static(b"\r"),
                vec![bytes::Bytes::from_static(b"\x01")],
                Duration::ZERO,
                Some(Instant::now() + Duration::from_millis(200)),
                Box::new(observer(AgentKind::Grok, "from bus".into())),
            )
            .unwrap();
        let error = completion
            .recv_timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT)
            .unwrap()
            .unwrap_err();
        assert!(
            writes.try_recv().is_err(),
            "login composer with {gap} padding lines received editing keys, paste or Enter"
        );
        assert!(
            crate::terminal::runtime::PromptNotShown::is(&error),
            "{error}"
        );
    }
}

#[test]
fn captured_claude_subagent_footer_is_an_empty_composer() {
    let captured = include_str!("fixtures/claude_subagent_footer.txt");
    for footer in [
        "⏵⏵ auto mode on (shift+tab to cycle) · ← 1 agent",
        "⏵⏵ auto mode on (shift+tab to cycle)",
        "⏵⏵ bypass permissions on (shift+tab to cycle) · ← 2 agents",
        "shift+tab to cycle · ← 1 agent",
    ] {
        let screen = captured.replace("⏵⏵ auto mode on (shift+tab to cycle) · ← 1 agent", footer);
        assert_eq!(
            observe(AgentKind::Claude, &screen, "next message"),
            InputObservation::Empty,
            "{footer}"
        );
        let draft = screen.replacen("\n❯\n", "\n❯ unowned draft\n", 1);
        assert_eq!(
            observe(AgentKind::Claude, &draft, "next message"),
            InputObservation::Other,
            "{footer}"
        );
    }
}

#[test]
fn ownership_refusal_diagnostics_explain_checks_without_content() {
    const CHILD: &str = "COMPOSER_OWNERSHIP_LOG_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "server::api::agents::prompt::composer::tests::ownership_refusal_diagnostics_explain_checks_without_content", "--nocapture"])
            .env(CHILD, "1").output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success(),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            stdout
                .lines()
                .any(|line| line.starts_with("test result: ok. 1 passed; 0 failed;")),
            "{stdout}"
        );
        return;
    }
    use crate::terminal::runtime::SubmissionInspector;
    let capture = crate::utils::logging::test_capture::Capture::default();
    capture.run_filtered(crate::utils::logging::DEV_FILTER, || {
        let screen = include_str!("fixtures/claude_subagent_footer.txt").replacen(
            "\n❯\n",
            "\n❯ private-unowned-draft\n",
            1,
        );
        let inspector = observer(AgentKind::Claude, "private-payload".into());
        assert_eq!(inspector.observe(&screen), InputObservation::Other);
        inspector.diagnose_refusal(&screen, "initial_refusal", Some((2, 1)));
    });
    let logs = capture.text();
    assert!(logs.contains("bus.composer.ownership"), "{logs}");
    assert_eq!(
        logs.matches("event=\"bus.composer.ownership\"").count(),
        1,
        "{logs}"
    );
    for field in [
        "composer_frame=true",
        "body_present=true",
        "body_empty=false",
        "normalized_match=false",
        "collapsed_match=false",
        "image_match=false",
        "expected_bytes=15",
        "body_bytes=21",
    ] {
        assert!(logs.contains(field), "missing {field}: {logs}");
    }
    assert!(!logs.contains("private-unowned-draft"));
    assert!(!logs.contains("private-payload"));
    assert!(!logs.contains("libtv-app"));
}

#[test]
fn codex_approval_with_model_footer_is_not_an_editable_composer() {
    let screen = "Would you like to run the following command?\n\n$ printf muse-safe-probe\n\n› 1. Allow this stage once (y)\n  2. Always allow in this workspace: printf muse-safe-probe ... (p)\n  3. Abort the entire command (esc)\n────────────────\ngpt-5.4 · minimal · /workspace";
    assert_eq!(
        observe(AgentKind::Codex, screen, "first message"),
        InputObservation::Unavailable
    );
}

#[test]
fn codex_trust_controls_are_never_owned_composer_input() {
    for screen in [
        "Hooks need review\n3 hooks are new or changed.\n› 1. Review hooks\n2. Trust all and continue\n3. Continue without trusting (hooks won't run)\nPress enter to confirm or esc to go back\n",
        "> You are in /tmp/project\nDo you trust the contents of this directory?\n› 1. Yes, continue\n2. No, quit\nPress enter to continue\n",
        include_str!("../../../../../tests/fixtures/codex-question/collapsed.txt"),
    ] {
        assert_eq!(observe(AgentKind::Codex, screen, "from bus"), InputObservation::Unavailable, "{screen}");
    }
}

#[tokio::test]
async fn startup_controls_visible_after_validation_receive_no_input() {
    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(100, 24, 32);
    runtime.test_submission_clock().unwrap().pause();
    runtime.test_process_pty_bytes(
        concat!(
            "Hooks need review\r\n3 hooks are new or changed.\r\n",
            "› 1. Review hooks\r\n2. Trust all and continue\r\n",
            "3. Continue without trusting (hooks won't run)\r\n",
            "Press enter to confirm or esc to go back\r\n",
        )
        .as_bytes(),
    );
    // The dialog appeared after native identity/readiness validation but
    // before the asynchronous writer looked at the current screen.
    let completion = runtime
        .queue_observed_input_with_inspector(
            bytes::Bytes::from_static(b"first room message"),
            bytes::Bytes::from_static(b"\r"),
            vec![bytes::Bytes::from_static(b"\x01")],
            std::time::Duration::ZERO,
            None,
            Box::new(observer(AgentKind::Codex, "first room message".into())),
        )
        .unwrap();
    let error = completion
        .recv_timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT)
        .unwrap()
        .unwrap_err();
    assert!(
        writes.try_recv().is_err(),
        "trust chooser must receive no editing keys, paste or Enter"
    );
    assert!(
        crate::terminal::runtime::PromptNotShown::is(&error),
        "{error}"
    );
}

#[test]
fn cursor_current_idle_and_steering_placeholders_are_empty_composers() {
    for placeholder in [
        "Plan, search, build anything",
        "Add a follow-up",
        "Add a follow-up — /plan to review and build",
    ] {
        let screen = format!(" > {placeholder}\n / commands · @ files");
        assert_eq!(
            observe(AgentKind::Cursor, &screen, "from bus"),
            InputObservation::Empty,
            "{placeholder}"
        );
    }
    assert_eq!(
        observe(
            AgentKind::Cursor,
            " > Add a follow-up              ctrl+c to stop",
            "from bus"
        ),
        InputObservation::Empty
    );
    assert_eq!(
        observe(
            AgentKind::Cursor,
            " > from bus              ctrl+c to stop",
            "from bus"
        ),
        InputObservation::Pending
    );
}

#[test]
fn dim_collapsed_pastes_are_owned_input_not_empty_suggestions() {
    let text = "paragraph one\nparagraph two\nparagraph three";
    let cases = [
        (
            AgentKind::Codex,
            format!(
                "› \x1b[2m[Pasted Content {} chars]\x1b[0m\n\nGPT-6",
                text.chars().count()
            ),
        ),
        (
            AgentKind::Claude,
            "────────────────\n❯ \x1b[2m[Pasted text #7 +2 lines]\x1b[0m\n────────────────".into(),
        ),
        (
            AgentKind::Cursor,
            " > \x1b[2m[Pasted text #1 +3 lines]\x1b[0m\n / commands · @ files".into(),
        ),
    ];
    for (kind, screen) in cases {
        assert_eq!(
            observe(kind, &screen, text),
            InputObservation::Pending,
            "{kind:?}"
        );
        assert_eq!(
            observe(kind, &screen, "different text"),
            InputObservation::Other,
            "{kind:?}"
        );
    }
}

#[test]
fn multiline_input_preserves_blank_lines_and_wrapped_text() {
    let text = "first paragraph\n\nsecond paragraph";
    for (kind, screen) in [
        (
            AgentKind::Codex,
            "› first paragraph\n\n  second paragraph\n\n  GPT-6 · /repo\n  ? for shortcuts",
        ),
        (
            AgentKind::Claude,
            "────────────────\n❯ first paragraph\n\n  second paragraph\n────────────────",
        ),
        (
            AgentKind::Cursor,
            " > first paragraph\n\n  second paragraph\n / commands · @ files",
        ),
    ] {
        assert_eq!(
            observe(kind, screen, text),
            InputObservation::Pending,
            "{kind:?}"
        );
    }
}

#[test]
fn codex_composer_check_accepts_only_empty_prompt_states() {
    for screen in [
        "history\n›\n  gpt-5.6-sol",
        "history\n› Ask Codex to do anything\n  gpt-5.6-sol",
        "history\n› Use /skills to list available skills\n  gpt-5.6-sol",
    ] {
        assert_eq!(
            observe(AgentKind::Codex, screen, ""),
            InputObservation::Empty,
            "{screen}"
        );
    }
    for screen in [
        "",
        "history without a prompt",
        "history\n› draft already present\n  gpt-5.6-sol",
        "history\n› check the logs\n  hello?\n  gpt-5.6-sol",
    ] {
        assert_ne!(
            observe(AgentKind::Codex, screen, ""),
            InputObservation::Empty,
            "{screen}"
        );
    }
}

#[test]
fn claude_fresh_startup_suggestion_is_not_a_developer_draft() {
    // Claude Code 2.1.309 after folder trust, before any keypress.
    // bus.composer.ownership: cursor (2, 41), faint_chars 0, body
    // `Try "refactor <filepath>"`. The raw PTY paints that line with no SGR.
    // Colour does not separate this placeholder from a typed draft, so the
    // empty reading requires the pane to still be untouched since launch.
    let captured = include_str!("fixtures/claude_2_1_309_startup_suggestion.txt");
    assert_eq!(
        observe_since_launch(AgentKind::Claude, captured, "from bus", Some((2, 41)), true),
        InputObservation::Empty
    );
    assert_ne!(
        observe_with_cursor(AgentKind::Claude, captured, "from bus", Some((2, 41))),
        InputObservation::Empty,
        "the same screen is a draft until launch history says it is untouched"
    );
    assert_ne!(
        observe(AgentKind::Claude, captured, "from bus"),
        InputObservation::Empty,
        "the same screen is a draft until the cursor is known"
    );

    let rule = "─".repeat(20);
    let screen = |input: &str| format!("● done\n\n{rule}\n{input}\n{rule}\n  ⏵⏵ auto mode on");
    let prompt_row = 3u16;
    let start = Some((2, prompt_row));
    for suggestion in [
        "Try \"fix typecheck errors\"",
        "Try \"how does <filepath> work?\"",
        "Try \"fix lint errors\"",
        "Try \"edit <filepath> to...\"",
    ] {
        let painted = screen(&format!("❯\u{a0}{suggestion}"));
        assert_eq!(
            observe_since_launch(AgentKind::Claude, &painted, "from bus", start, true),
            InputObservation::Empty,
            "{suggestion}"
        );
        assert_ne!(
            observe_with_cursor(AgentKind::Claude, &painted, "from bus", start),
            InputObservation::Empty,
            "{suggestion}"
        );
    }
    // Tab accepts the placeholder and parks the cursor after the text.
    let accepted = screen("❯\u{a0}Try \"fix typecheck errors\"");
    let end = 2 + u16::try_from("Try \"fix typecheck errors\"".chars().count()).unwrap();
    assert_ne!(
        observe_since_launch(
            AgentKind::Claude,
            &accepted,
            "from bus",
            Some((end, prompt_row)),
            true
        ),
        InputObservation::Empty
    );
    for typed in [
        "❯\u{a0}Try the linux-lint recipe",
        "❯\u{a0}Try \"fix typecheck errors\" please",
        "❯\u{a0}master is where I coordinate",
    ] {
        assert_ne!(
            observe_since_launch(AgentKind::Claude, &screen(typed), "from bus", start, true),
            InputObservation::Empty,
            "{typed}"
        );
    }
}

#[test]
fn claude_suggestion_shaped_developer_draft_at_start_is_not_empty() {
    let rule = "─".repeat(20);
    let draft = "Try \"fix typecheck errors\"";
    let screen = format!("● done\n\n{rule}\n❯\u{a0}{draft}\n{rule}\n  ⏵⏵ auto mode on");
    assert_eq!(
        observe_with_cursor(AgentKind::Claude, &screen, "from bus", Some((2, 3))),
        InputObservation::Other,
        "a developer can type this exact draft and move the cursor home with Ctrl+A"
    );
}

#[test]
fn typed_try_quote_at_first_cell_stays_occupied() {
    let rule = "─".repeat(20);
    let prompt_row = 3u16;
    let start = Some((2, prompt_row));
    let frame = |body: &str| format!("● done\n\n{rule}\n{body}\n{rule}\n  ⏵⏵ auto mode on");
    let mut wiped = Vec::new();
    for (label, screen) in [
        (
            "single-line typed draft",
            frame("❯\u{a0}Try \"ship the fix\""),
        ),
        (
            "captured 2.1.309 layout with a typed draft",
            include_str!("fixtures/claude_2_1_309_startup_suggestion.txt")
                .replace("Try \"refactor <filepath>\"", "Try \"ship the fix\""),
        ),
        (
            "multi-line typed draft",
            frame("❯\u{a0}Try \"ship the fix\nthen land it\""),
        ),
        (
            "narrow wrapped typed draft",
            frame("❯\u{a0}Try \"ship the\nfix\""),
        ),
    ] {
        let cursor = if label == "captured 2.1.309 layout with a typed draft" {
            Some((2, 41))
        } else {
            start
        };
        if observe_with_cursor(AgentKind::Claude, &screen, "from bus", cursor)
            == InputObservation::Empty
        {
            wiped.push(label);
        }
    }
    assert!(
        wiped.is_empty(),
        "developer drafts cleared because they match Try \"...\" with the cursor on the first cell: {wiped:?}"
    );
}

fn paint_try_quote_at_cursor_start(runtime: &crate::terminal::TerminalRuntime, draft: &str) {
    let rule = "─".repeat(20);
    runtime.test_process_pty_bytes(b"\x1b[2J\x1b[H");
    runtime.test_process_pty_bytes(format!("{rule}\r\n❯\u{a0}{draft}").as_bytes());
    // 1-based row 2, column 3 is the 'T' (❯ and NBSP are each one cell).
    runtime.test_process_pty_bytes(b"\x1b[2;3H");
}

async fn queued_prompt_bytes(
    runtime: &crate::terminal::TerminalRuntime,
    writes: &mut tokio::sync::mpsc::Receiver<bytes::Bytes>,
) -> (Vec<bytes::Bytes>, std::io::Result<()>) {
    let completion = runtime
        .queue_observed_input_with_inspector(
            bytes::Bytes::from_static(b"from bus"),
            bytes::Bytes::from_static(b"\r"),
            vec![bytes::Bytes::from_static(b"\x01")],
            std::time::Duration::ZERO,
            // confirmation_budget is 2s and withdrawal_budget is 1s, so a shorter
            // caller deadline is already in the past by the time the paste is queued.
            Some(std::time::Instant::now() + std::time::Duration::from_secs(4)),
            Box::new(observer(AgentKind::Claude, "from bus".into())),
        )
        .unwrap();
    let result = completion
        .recv_timeout(std::time::Duration::from_secs(6))
        .unwrap_or_else(|error| Err(std::io::Error::other(error)));
    let mut queued = Vec::new();
    while let Ok(bytes) = writes.try_recv() {
        queued.push(bytes);
    }
    (queued, result)
}

fn pasted_over(queued: &[bytes::Bytes]) -> bool {
    queued.iter().any(|bytes| bytes.as_ref() == b"from bus")
}

#[tokio::test]
async fn launch_window_only_forwarded_keys_protect_a_try_quote_draft() {
    let draft = "Try \"fix typecheck errors\"";
    let mut failures = Vec::new();

    // Control: an untouched placeholder must still be pasted. If this fails, the screen or cursor is wrong.
    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 12, 8);
    paint_try_quote_at_cursor_start(&runtime, draft);
    let (queued, result) = queued_prompt_bytes(&runtime, &mut writes).await;
    if !pasted_over(&queued) {
        failures.push(format!(
            "harness: untouched placeholder was not pasted: {queued:?} {result:?} screen={:?}",
            runtime.visible_ansi()
        ));
    }

    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 12, 8);
    paint_try_quote_at_cursor_start(&runtime, draft);
    runtime
        .try_send_developer_bytes(bytes::Bytes::from_static(b"\x01"))
        .unwrap();
    let _ = writes.recv().await;
    let (queued, result) = queued_prompt_bytes(&runtime, &mut writes).await;
    if pasted_over(&queued) {
        failures.push(format!(
            "harness: a forwarded Ctrl+A still let delivery paste over {draft:?}: {queued:?} {result:?} screen={:?}",
            runtime.visible_ansi()
        ));
    }

    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 12, 8);
    paint_try_quote_at_cursor_start(&runtime, draft);
    // pane send-text, pane send-input, pane send-keys, and agent send-keys
    // use the same accepted-input path as a forwarded key.
    runtime
        .try_send_developer_bytes(bytes::Bytes::copy_from_slice(draft.as_bytes()))
        .unwrap();
    while writes.try_recv().is_ok() {}
    let (queued, result) = queued_prompt_bytes(&runtime, &mut writes).await;
    if pasted_over(&queued) {
        failures.push(format!(
            "text injected without developer forwarding was pasted over: {queued:?} {result:?} screen={:?}",
            runtime.visible_ansi()
        ));
    }

    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 12, 1);
    paint_try_quote_at_cursor_start(&runtime, draft);
    runtime
        .try_send_bytes(bytes::Bytes::from_static(b"x"))
        .unwrap();
    let rejected = runtime.try_send_developer_bytes(bytes::Bytes::from_static(b"T"));
    if rejected.is_ok() {
        failures.push("harness: developer key was accepted on a full channel".to_owned());
    }
    let _ = writes.try_recv();
    let (queued, result) = queued_prompt_bytes(&runtime, &mut writes).await;
    if !pasted_over(&queued) {
        failures.push(format!(
            "a developer key that never reached the pane left the placeholder undeliverable: {queued:?} {result:?} screen={:?}",
            runtime.visible_ansi()
        ));
    }

    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
fn claude_input_check_ignores_suggestions_and_finds_typed_text() {
    let rule = "─".repeat(20);
    let screen = |input: &str| format!("● done\n\n{rule}\n{input}\n{rule}\n  ⏵⏵ auto mode on");
    for empty in [
        screen("❯\u{a0}"),
        // Claude's dimmed prompt suggestion, as captured from a live pane.
        screen("❯\u{a0}\x1b[0m\x1b[2madd the just linux-lint recipe\x1b[0m"),
        // The cursor cell drawn inverse over the suggestion's first letter.
        screen("❯ \x1b[7ma\x1b[0m\x1b[2mdd the recipe\x1b[0m"),
        // An earlier prompt in the history above the box is not the box.
        format!("❯ ok is it merged?\n\n{rule}\n❯\u{a0}\n{rule}"),
    ] {
        assert_eq!(
            observe(AgentKind::Claude, &empty, ""),
            InputObservation::Empty,
            "{empty:?}"
        );
    }
    for typed in [
        screen("❯\u{a0}master is where I coordinate"),
        // A 24-bit color's "2" is not dim.
        screen("❯ \x1b[38;2;200;200;200mtyped\x1b[0m"),
        // A wrapped second line holds the typed text.
        format!("{rule}\n❯\u{a0}\n  second line\n{rule}"),
        // No visible input box: Bus cannot tell, so it waits.
        "● working".to_owned(),
    ] {
        assert_ne!(
            observe(AgentKind::Claude, &typed, ""),
            InputObservation::Empty,
            "{typed:?}"
        );
    }
}

#[test]
fn wrapped_cursor_prompt_keeps_model_name_at_start_of_continuation() {
    let screen = " > Compare outputs for\n   GPT-6 and Claude\n / commands · @ files";
    assert_eq!(
        observe(
            AgentKind::Cursor,
            screen,
            "Compare outputs for GPT-6 and Claude"
        ),
        InputObservation::Pending
    );
}

/// Screens captured from the installed providers after Bus's bracketed paste
/// of `text\n"<image path>"` (Claude Code 2.1.296, codex-cli 0.162.0, Cursor
/// Agent 2026.10.01): a real 120x32 PTY rendered by a VT emulator, with no
/// Enter ever sent. The capture directory is kept verbatim in the paths.
const CAPTURE: &str =
    "/private/tmp/claude-501/-Users-dylanliu-work-bus/d274b864-9483-4f60-b030-d05748dd5124/scratchpad/capture";

fn captured_payload(text: &str, dir: &str, images: usize) -> String {
    let quoted = (0..images)
        .map(|index| {
            let suffix = if index == 0 {
                String::new()
            } else {
                format!("-{index}")
            };
            format!("\"{CAPTURE}/{dir}/paste-0123456789abcdef{suffix}.png\"")
        })
        .collect::<Vec<_>>()
        .join(" ");
    if text.is_empty() {
        quoted
    } else {
        format!("{text}\n{quoted}")
    }
}

#[test]
fn claude_shell_escaped_screenshot_chip_can_receive_enter_and_neighbors_stay_put() {
    let path = "/Users/dylanliu/Downloads/Screenshot\\ 2026-11-15\\ at\\ 10.27.59\u{202f}PM.png";
    let loading = "when thumbnail strips are loading we should still show a background solid color";
    let color = "I think it was a green color. don't show black";
    // The incident paste kept a trailing ASCII space on the path and both captions.
    let typed = format!("[Bus message 14882 from you]\n{path} \n{loading} \n{color} ");
    let chip = format!("[Image #205][Bus message 14882 from you]\n{loading} \n{color} ");
    let frame = |body: &str| format!("────────────────\n❯ {body}\n────────────────");
    let screen = frame(&chip);
    assert_eq!(
        observe(AgentKind::Claude, &screen, &typed),
        InputObservation::Pending
    );
    assert!(paste_ready(AgentKind::Claude, &screen, &typed));
    let follow_up = "do this as a separate bugfix for video editor";
    assert_eq!(
        observe(AgentKind::Claude, &screen, follow_up),
        InputObservation::Other,
        "a follow-up must not be submitted into the unsent image draft"
    );
    assert!(!paste_ready(AgentKind::Claude, &screen, follow_up));
    let follow_screen = frame(follow_up);
    assert_eq!(
        observe(AgentKind::Claude, &follow_screen, follow_up),
        InputObservation::Pending
    );
    assert!(paste_ready(AgentKind::Claude, &follow_screen, follow_up));
    let plain = frame("alpha");
    assert_eq!(
        observe(AgentKind::Claude, &plain, "alpha"),
        InputObservation::Pending
    );
    let multiline = frame("alpha\nbeta");
    assert_eq!(
        observe(AgentKind::Claude, &multiline, "alpha\nbeta"),
        InputObservation::Pending
    );
    assert!(paste_ready(AgentKind::Claude, &multiline, "alpha\nbeta"));
    let image_only = "/tmp/Screenshot\\ 2026-11-15\\ at\\ 10.27.59\u{202f}PM.png";
    let only = frame("[Image #1]");
    assert_eq!(
        observe(AgentKind::Claude, &only, image_only),
        InputObservation::Pending
    );
    assert!(paste_ready(AgentKind::Claude, &only, image_only));
    let codex = |body: &str| format!("────────────────\n› {body}\n────────────────");
    assert_eq!(
        observe(AgentKind::Codex, &codex(&typed), &typed),
        InputObservation::Pending,
        "codex keeps the escaped path as text"
    );
    assert_eq!(
        observe(AgentKind::Codex, &codex(&chip), &typed),
        InputObservation::Other
    );
    let footer =
        "  Enter:send  │  Shift+Enter/Opt+Enter:newline  │  Shift+Tab:mode  │  Ctrl+.:shortcuts";
    let grok_text = "keep the green background";
    let grok = grok_native_composer(&[grok_text], footer);
    assert_eq!(
        observe(AgentKind::Grok, &grok, grok_text),
        InputObservation::Pending
    );
    let grok_lines = grok_native_composer(&["alpha", "beta"], footer);
    assert_eq!(
        observe(AgentKind::Grok, &grok_lines, "alpha\nbeta"),
        InputObservation::Pending
    );
}

#[test]
fn claude_shows_a_pasted_image_path_as_a_leading_image_chip_that_is_still_our_draft() {
    for (screen, text, dir) in [
        (
            include_str!("fixtures/claude_image_paste.txt"),
            "please review this screenshot",
            "work-claude",
        ),
        (
            include_str!("fixtures/claude_image_multiline_paste.txt"),
            "first line\nsecond line\nthird line",
            "work-claude-multiline",
        ),
        (
            include_str!("fixtures/claude_image_only_paste.txt"),
            "",
            "work-claude-image-only",
        ),
    ] {
        let expected = captured_payload(text, dir, 1);
        assert_eq!(
            observe(AgentKind::Claude, screen, &expected),
            InputObservation::Pending,
            "{screen}"
        );
    }
    // Two paths on one line stay literal text in Claude's composer.
    assert_eq!(
        observe(
            AgentKind::Claude,
            include_str!("fixtures/claude_two_images_paste.txt"),
            &captured_payload("please review this screenshot", "work-claude-two", 2)
        ),
        InputObservation::Pending
    );
}

/// Captured like the screens above, from Claude Code 2.1.306 in a 120x45 PTY:
/// image lines lifted beside text long enough to collapse into one paste chip.
const CAPTURE_COLLAPSED: &str =
    "/private/tmp/claude-501/-Users-dylanliu-work-bus/0442051f-5cb4-4c5e-85b0-2f3af02e3a36/scratchpad/capture";

fn collapsed_image(dir: &str, suffix: &str) -> String {
    format!("\"{CAPTURE_COLLAPSED}/{dir}/paste-0123456789abcdef{suffix}.png\"")
}

#[test]
fn claude_shows_lifted_images_beside_a_collapsed_paste_that_is_still_our_draft() {
    for (screen, expected) in [
        (
            include_str!("fixtures/claude_image_long_paste.txt"),
            format!(
                "first line\nsecond line\nthird line\nfourth line\n{}",
                collapsed_image("work-claude-long", "")
            ),
        ),
        (
            include_str!("fixtures/claude_image_long_line_paste.txt"),
            format!(
                "{}\n{}",
                ["review"; 200].join(" "),
                collapsed_image("work-claude-long-line", "")
            ),
        ),
        // Image lines between text lines; the chips are joined by a space.
        (
            include_str!("fixtures/claude_interleaved_images_long_paste.txt"),
            format!(
                "first line\n{}\nsecond line\n\nthird line\n{}\nfourth line",
                collapsed_image("work-claude-interleaved", ""),
                collapsed_image("work-claude-interleaved", "-1")
            ),
        ),
    ] {
        assert_eq!(
            observe(AgentKind::Claude, screen, &expected),
            InputObservation::Pending,
            "{screen}"
        );
    }
}

#[test]
fn a_collapsed_paste_beside_image_chips_is_ours_only_with_our_line_and_image_counts() {
    let screen = include_str!("fixtures/claude_image_long_paste.txt");
    let image = collapsed_image("work-claude-long", "");
    for expected in [
        format!("first line\nsecond line\nthird line\n{image}"),
        format!("first line\nsecond line\nthird line\nfourth line\nfifth line\n{image}"),
        "first line\nsecond line\nthird line\nfourth line".to_owned(),
        format!("first line\nsecond line\nthird line\nfourth line\n{image}\n{image}"),
        "first line\nsecond line\nthird line\nfourth line\n\"/tmp/notes.diff\"".to_owned(),
    ] {
        assert_eq!(
            observe(AgentKind::Claude, screen, &expected),
            InputObservation::Other,
            "{expected}"
        );
    }
    let one_line = include_str!("fixtures/claude_image_long_line_paste.txt");
    assert_eq!(
        observe(
            AgentKind::Claude,
            one_line,
            &format!("first line\nsecond line\n{image}")
        ),
        InputObservation::Other
    );
}

#[test]
fn an_image_chip_never_makes_someone_elses_draft_ours() {
    let screen = include_str!("fixtures/claude_image_paste.txt");
    for expected in [
        captured_payload("please review this", "work-claude", 1),
        captured_payload("please review this screenshot", "work-claude", 0),
        "please review this screenshot\n\"/tmp/notes.diff\"".to_owned(),
        captured_payload("please review this screenshot", "work-claude", 2),
    ] {
        assert_eq!(
            observe(AgentKind::Claude, screen, &expected),
            InputObservation::Other,
            "{expected}"
        );
    }
}

/// codex-cli 0.163.0, captured beside the Claude screens above: a paste that
/// is only one quoted image path becomes an attachment chip. With text, or with
/// two paths, Codex keeps the paste as text.
#[test]
fn codex_shows_a_lone_pasted_image_path_as_an_image_chip_that_is_still_our_draft() {
    let screen = include_str!("fixtures/codex_image_only_paste.txt");
    let image = collapsed_image("work-codex-image-only", "");
    assert_eq!(
        observe(AgentKind::Codex, screen, &image),
        InputObservation::Pending
    );
    for expected in [
        format!("please review this screenshot\n{image}"),
        format!("{image} {}", collapsed_image("work-codex-image-only", "-1")),
        "\"/tmp/notes.diff\"".to_owned(),
    ] {
        assert_eq!(
            observe(AgentKind::Codex, screen, &expected),
            InputObservation::Other,
            "{expected}"
        );
    }
}

#[test]
fn codex_image_chips_and_reply_instruction_are_owned_only_together() {
    let text = "worker:\n[Bus message 17; answer with bus send --reply-to 17 --as 3 --text 'YOUR ANSWER']\nreview\n\nall pixels";
    for (chips, images) in [
        ("[Image #1]", "\"/tmp/a.png\""),
        ("[Image #1] [Image #2]", "\"/tmp/a.png\"\n\"/tmp/b.png\""),
    ] {
        let expected = format!("{text}\n{images}");
        assert_eq!(
            observe(
                AgentKind::Codex,
                &format!("› {expected}\n\n GPT-6 · /repo"),
                &expected
            ),
            InputObservation::Pending,
            "a literal draft can be Codex's image-decode fallback"
        );
        for body in [
            format!("{chips}{text}"),
            format!("{chips}[Pasted Content {} chars]", text.chars().count()),
        ] {
            let screen = format!("› {body}\n\n GPT-6 · /repo\n ? for shortcuts");
            assert_eq!(
                observe(AgentKind::Codex, &screen, &expected),
                InputObservation::Pending
            );
            for wrong in [
                text.to_owned(),
                format!("{expected}\n\"/tmp/extra.png\""),
                expected.replace("reply-to 17", "reply-to 1700"),
            ] {
                assert_eq!(
                    observe(AgentKind::Codex, &screen, &wrong),
                    InputObservation::Other,
                    "{wrong}"
                );
            }
        }
    }
}

#[test]
fn combined_image_path_paste_is_owned_literal_text_in_codex_and_cursor() {
    let expected = |dir| captured_payload("please review this screenshot", dir, 1);
    assert_eq!(
        observe(
            AgentKind::Codex,
            include_str!("fixtures/codex_image_paste.txt"),
            &expected("work-codex")
        ),
        InputObservation::Pending
    );
    assert_eq!(
        observe(
            AgentKind::Cursor,
            include_str!("fixtures/cursor_image_paste.txt"),
            &expected("work-cursor")
        ),
        InputObservation::Pending
    );
}

#[test]
fn current_cursor_composer_uses_an_arrow_prompt_inside_half_block_borders() {
    assert_eq!(
        observe(
            AgentKind::Cursor,
            include_str!("fixtures/cursor_empty.txt"),
            "from bus"
        ),
        InputObservation::Empty
    );
}

#[test]
fn codex_draft_quoting_approval_footer_text_is_still_our_pending_draft() {
    for text in [
        "Reply when you see Allow command? in your pane",
        "If it says enter to submit answer, stop",
    ] {
        let screen = format!("history\n› {text}\n\n  gpt-5.6-sol · /repo");
        assert_eq!(
            observe(AgentKind::Codex, &screen, text),
            InputObservation::Pending,
            "{screen}"
        );
    }
}

#[test]
fn codex_draft_with_a_numbered_list_is_still_our_pending_draft() {
    let text = "1. run the tests\n2. open the PR";
    let screen = "history\n› 1. run the tests\n  2. open the PR\n\n  gpt-5.6-sol · /repo";
    assert_eq!(
        observe(AgentKind::Codex, screen, text),
        InputObservation::Pending,
        "{screen}"
    );
}

#[test]
fn claude_draft_quoting_dynamic_workflow_prompt_is_still_our_pending_draft() {
    let rule = "─".repeat(20);
    let text = "If you see Run a dynamic workflow? press esc to cancel";
    let screen = format!("● done\n\n{rule}\n❯\u{a0}{text}\n{rule}\n  ⏵⏵ auto mode on");
    assert_eq!(
        observe(AgentKind::Claude, &screen, text),
        InputObservation::Pending,
        "{screen}"
    );
}

#[tokio::test]
async fn codex_numbered_list_message_is_submitted_after_its_draft_renders() {
    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(100, 24, 32);
    runtime.test_process_pty_bytes("history\r\n›\r\n\r\n  gpt-5.6-sol · /repo".as_bytes());
    let text = "1. run the tests\n2. open the PR";
    runtime.test_submission_clock().unwrap().pause();
    let completion = runtime
        .queue_observed_input_with_inspector(
            bytes::Bytes::from_static(b"1. run the tests\n2. open the PR"),
            bytes::Bytes::from_static(b"\r"),
            vec![bytes::Bytes::from_static(b"\x01")],
            std::time::Duration::ZERO,
            Some(std::time::Instant::now() + std::time::Duration::from_secs(2)),
            Box::new(observer(AgentKind::Codex, text.into())),
        )
        .unwrap();
    let paste = tokio::time::timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT, writes.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(paste.starts_with(b"1. run"), "{paste:?}");
    runtime.test_process_pty_bytes(
        "\x1b[2J\x1b[Hhistory\r\n› 1. run the tests\r\n  2. open the PR\r\n\r\n  gpt-5.6-sol · /repo"
            .as_bytes(),
    );
    let enter =
        tokio::time::timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT, writes.recv()).await;
    assert!(
        matches!(&enter, Ok(Some(bytes)) if bytes.as_ref() == b"\r"),
        "the rendered numbered-list draft must receive Enter: {enter:?}; result {:?}",
        completion.recv_timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT)
    );
    runtime.test_process_pty_bytes(
        "\x1b[2J\x1b[Hhistory\r\n›\r\n\r\n  gpt-5.6-sol · /repo".as_bytes(),
    );
    assert!(completion
        .recv_timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT)
        .unwrap()
        .is_ok());
}

#[test]
fn claude_transcript_quoting_dynamic_workflow_prompt_leaves_an_empty_composer() {
    let rule = "─".repeat(20);
    let screen = format!(
        "● Claude showed: Run a dynamic workflow? (esc to cancel)\n\n{rule}\n❯\u{a0}\n{rule}\n  ⏵⏵ auto mode on"
    );
    assert_eq!(
        observe(AgentKind::Claude, &screen, ""),
        InputObservation::Empty,
        "{screen}"
    );
}

#[test]
fn claude_draft_with_a_numbered_list_is_still_our_pending_draft() {
    let rule = "─".repeat(20);
    let text = "1. run the tests\n2. open the PR";
    let screen = format!(
        "● done\n\n{rule}\n❯\u{a0}1. run the tests\n  2. open the PR\n{rule}\n  ⏵⏵ auto mode on"
    );
    assert_eq!(
        observe(AgentKind::Claude, &screen, text),
        InputObservation::Pending,
        "{screen}"
    );
}

#[test]
fn captured_dialogs_are_never_editable_composers() {
    let rule = "─".repeat(64);
    let claude_bash = format!(
        "{rule}\n Bash command\n\n   curl -sS -o /tmp/probe.html https://example.com\n   Download example.com to /tmp/probe.html\n\n This command requires approval\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again for: curl *\n   3. No\n\n Esc to cancel · Tab to amend · ctrl+e to explain\n"
    );
    let claude_trust = format!(
        "{rule}\n Accessing workspace:\n\n /Users/dev/work/bus\n\n Quick safety check: Is this a project you created or one you trust?\n\n Claude Code'll be able to read, edit, and execute files here.\n\n ❯ 1. Yes, I trust this folder\n   2. No, exit\n\n Enter to confirm · Esc to cancel\n"
    );
    let claude_question = "☐ Approach\n\nWhich storage should the cache use?\n\n❯ 1. Redis\n     Shared across workers\n  2. In memory\n     Fastest, lost on restart\n  3. Type something.\n────────────────────────────────\n  4. Chat about this\n\nEnter to select · ↑/↓ to navigate · Esc to cancel\n";
    for screen in [claude_bash.as_str(), claude_trust.as_str(), claude_question] {
        assert_eq!(
            observe(AgentKind::Claude, screen, "from bus"),
            InputObservation::Unavailable,
            "{screen}"
        );
    }
    for screen in [
        "Would you like to run the following command?\n\n$ printf muse-safe-probe\n\n› 1. Allow this stage once (y)\n  2. Always allow in this workspace: printf muse-safe-probe ... (p)\n  3. Abort the entire command (esc)\n────────────────\ngpt-5.4 · minimal · /workspace",
        "Which option should I use?\n\n› 1. Alpha\n  2. Beta\n\nEnter to select · ↑/↓ to move · Tab for an optional note · Esc to interrupt\n\n────────────────\n⟩\n────────────────\ngpt-5.4 · minimal · /workspace",
        include_str!("../../../../../tests/fixtures/codex-question/expanded.txt"),
        include_str!("../../../../../tests/fixtures/codex-question/other-selected.txt"),
        include_str!("../../../../../tests/fixtures/codex-question/other-typed.txt"),
        include_str!("../../../../../tests/fixtures/codex-update/chooser-0.162.txt"),
    ] {
        assert_eq!(
            observe(AgentKind::Codex, screen, "from bus"),
            InputObservation::Unavailable,
            "{screen}"
        );
    }
}

// Captured from real cursor-agent 2026.10.14-0f9edde at 131x45.
// Its composer uses background-only rows, with no half-block border glyphs.
#[test]
fn cursor_background_composer_excludes_model_and_directory_footer() {
    assert_eq!(
        observe(
            AgentKind::Cursor,
            include_str!("fixtures/cursor_20261014_empty.ansi"),
            "from bus",
        ),
        InputObservation::Empty,
    );
    let screen = include_str!("fixtures/cursor_20261014_draft.ansi");
    assert_eq!(
        observe(
            AgentKind::Cursor,
            screen,
            "first line\n\nGPT-6 and Claude\nlast line"
        ),
        InputObservation::Pending,
    );
    assert_eq!(
        observe(AgentKind::Cursor, screen, "first line"),
        InputObservation::Other,
        "wrapped input remains part of the draft",
    );
}

#[tokio::test]
async fn cursor_background_composer_receives_paste_then_enter() {
    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(131, 45, 32);
    let show = |screen: &str| {
        runtime.test_process_pty_bytes(b"\x1b[2J\x1b[H");
        runtime.test_process_pty_bytes(
            screen
                .replace("\r\n", "\n")
                .replace('\n', "\r\n")
                .as_bytes(),
        );
    };
    show(include_str!("fixtures/cursor_20261014_empty.ansi"));
    let text = "first line\n\nGPT-6 and Claude\nlast line";
    runtime.test_submission_clock().unwrap().pause();
    let completion = super::super::queue_prompt_input(
        &runtime,
        AgentKind::Cursor,
        text.into(),
        true,
        std::time::Duration::ZERO,
        Some(std::time::Instant::now() + std::time::Duration::from_secs(2)),
        None,
        false,
    )
    .unwrap();
    let paste = tokio::time::timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT, writes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        paste.as_ref(),
        text.as_bytes(),
        "an empty composer must receive the prompt before editing keys"
    );
    show(include_str!("fixtures/cursor_20261014_draft.ansi"));
    let enter = tokio::time::timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT, writes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        enter.as_ref(),
        b"\r",
        "only the matching rendered draft receives Enter"
    );
    show(include_str!("fixtures/cursor_20261014_empty.ansi"));
    assert!(completion
        .recv_timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT)
        .unwrap()
        .is_ok());
}

#[tokio::test]
async fn cursor_submit_waits_through_a_blank_redraw_before_enter() {
    let (runtime, mut writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(131, 45, 32);
    let show = |screen: &str| {
        runtime.test_process_pty_bytes(b"\x1b[2J\x1b[H");
        runtime.test_process_pty_bytes(
            screen
                .replace("\r\n", "\n")
                .replace('\n', "\r\n")
                .as_bytes(),
        );
    };
    show(include_str!("fixtures/cursor_20261014_empty.ansi"));
    let text = "first line\n\nGPT-6 and Claude\nlast line";
    let clock = runtime.test_submission_clock().unwrap();
    clock.pause();
    // Hold the paste receipt so the clear lands before the submit guard runs.
    let release = clock.hold_next_write_completion();
    let completion = super::super::queue_prompt_input(
        &runtime,
        AgentKind::Cursor,
        text.into(),
        true,
        std::time::Duration::ZERO,
        Some(std::time::Instant::now() + std::time::Duration::from_secs(2)),
        None,
        false,
    )
    .unwrap();
    let paste = tokio::time::timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT, writes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(paste.as_ref(), text.as_bytes());
    runtime.test_process_pty_bytes(b"\x1b[2J\x1b[H");
    release.send(()).unwrap();
    show(include_str!("fixtures/cursor_20261014_draft.ansi"));
    let enter = tokio::time::timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT, writes.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(enter.as_ref(), b"\r");
    assert!(completion
        .recv_timeout(crate::terminal::runtime::NATIVE_TEST_TIMEOUT)
        .unwrap()
        .is_ok());
}

#[test]
fn cursor_background_composer_keeps_directory_tree_lines_in_the_draft() {
    let screen =
        include_str!("fixtures/cursor_20261014_draft.ansi").replace("GPT-6 and Claude", "└── src");
    assert_eq!(
        observe(
            AgentKind::Cursor,
            &screen,
            "first line\n\n└── src\nlast line"
        ),
        InputObservation::Pending,
        "a directory-tree continuation inside the shaded composer is draft text",
    );
}

#[test]
fn cursor_background_composer_ignores_changed_model_and_workspace_footers() {
    for model in [
        "Auto",
        "Claude Sonnet",
        "another model · memory 0%",
        "\x1b[48;5;2mAuto\x1b[49m",
    ] {
        let screen = include_str!("fixtures/cursor_20261014_empty.ansi")
            .replace("Grok 4.7 256K High", model)
            .replace("Run Everything", "Ask Before Running")
            .replace(
                "/private/tmp/bus-tui/cursor-capture/work",
                "/workspace/project",
            );
        assert_eq!(
            observe(AgentKind::Cursor, &screen, "from bus"),
            InputObservation::Empty
        );
    }
}

#[test]
fn background_color_tracking_keeps_claude_and_codex_composer_text_visible() {
    for style in ["\x1b[41m", "\x1b[104m", "\x1b[48;5;2m", "\x1b[48;2;2;7;22m"] {
        for (kind, screen) in [
            (
                AgentKind::Claude,
                format!("────────────────\n❯ {style}from bus\x1b[49m\x1b[0m\n────────────────"),
            ),
            (
                AgentKind::Codex,
                format!("› {style}from bus\x1b[49m\x1b[0m\nGPT-6 · /repo"),
            ),
        ] {
            assert_eq!(
                observe(kind, &screen, "from bus"),
                InputObservation::Pending,
                "{kind:?} {style:?}"
            );
        }
    }
}

#[test]
fn cursor_background_composer_ends_at_the_box_even_without_a_blank_separator() {
    let screen = include_str!("fixtures/cursor_20261014_draft.ansi");
    let lines: Vec<&str> = screen.lines().collect();
    let model = lines
        .iter()
        .position(|line| line.contains("Grok 4.7"))
        .expect("fixture footer");
    assert!(
        lines[model - 1].trim().is_empty(),
        "fixture has a separator"
    );
    let mut adjacent = lines.clone();
    adjacent.remove(model - 1);
    assert_eq!(
        observe(
            AgentKind::Cursor,
            &adjacent.join("\n"),
            "first line\n\nGPT-6 and Claude\nlast line"
        ),
        InputObservation::Pending,
    );
}

#[tokio::test]
async fn cursor_background_composer_keeps_blank_rows_painted_by_erase_line() {
    // A blank shaded row may be painted with erase-in-line under a background
    // color instead of explicit spaces; it is still inside the composer box.
    let runtime = crate::terminal::TerminalRuntime::test_with_channel_capacity(80, 24, 8).0;
    let bg = "\x1b[48;2;18;18;18m";
    let screen = [
        format!(" {bg}\x1b[K\x1b[0m"),
        format!(" {bg} → first line\x1b[K\x1b[0m"),
        format!(" {bg}\x1b[K\x1b[0m"),
        format!(" {bg}   last line\x1b[K\x1b[0m"),
        format!(" {bg}\x1b[K\x1b[0m"),
        String::new(),
        "  \x1b[2mGrok 4.7 256K High\x1b[0m".into(),
        "  \x1b[2m/workspace/project\x1b[0m".into(),
    ]
    .join("\r\n");
    runtime.test_process_pty_bytes(b"\x1b[2J\x1b[H");
    runtime.test_process_pty_bytes(screen.as_bytes());
    let rendered = runtime.visible_ansi();
    assert_eq!(
        observe(AgentKind::Cursor, &rendered, "first line\n\nlast line"),
        InputObservation::Pending,
        "{rendered:?}"
    );
}

#[test]
fn cursor_half_block_composer_with_shaded_interior_still_ends_at_its_border() {
    let bg = "\x1b[48;2;18;18;18m";
    let fg = "\x1b[38;2;18;18;18m";
    let frame = |rows: &[&str]| {
        let mut lines = vec![format!(" {fg}▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄▄\x1b[0m")];
        lines.extend(
            rows.iter()
                .map(|row| format!(" {bg} {row}          \x1b[0m")),
        );
        lines.push(format!(" {fg}▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀▀\x1b[0m"));
        lines.push("  Grok 4.7 500K Extra High · MAX          Run Everything".into());
        lines.push("  /workspace/project".into());
        lines.join("\n")
    };
    assert_eq!(
        observe(
            AgentKind::Cursor,
            &frame(&["→ Plan, search, build anything"]),
            "from bus"
        ),
        InputObservation::Empty,
    );
    assert_eq!(
        observe(
            AgentKind::Cursor,
            &frame(&["→ first line", "", "  second line"]),
            "first line\n\nsecond line"
        ),
        InputObservation::Pending,
    );
}

#[test]
fn cursor_background_composer_collapsed_paste_is_owned_input() {
    let bg = "\x1b[48;2;18;18;18m";
    let screen = [
        format!(" {bg}                              \x1b[0m"),
        format!(" {bg} → [Pasted text #1 +4 lines]  \x1b[0m"),
        format!(" {bg}                              \x1b[0m"),
        String::new(),
        "  \x1b[2mGrok 4.7 256K High\x1b[0m".into(),
        "  \x1b[2m/workspace/project\x1b[0m".into(),
    ]
    .join("\n");
    assert_eq!(
        observe(AgentKind::Cursor, &screen, "a\nb\nc\nd"),
        InputObservation::Pending,
    );
    assert_eq!(
        observe(AgentKind::Cursor, &screen, "a\nb"),
        InputObservation::Other,
    );
}

#[test]
fn cursor_background_composer_keeps_border_and_footer_like_draft_lines() {
    for line in [
        "─ separator",
        "╰ nested",
        "▀ literal",
        "? for clarification",
        "/ commands to inspect",
    ] {
        let screen =
            include_str!("fixtures/cursor_20261014_draft.ansi").replace("GPT-6 and Claude", line);
        let expected = format!("first line\n\n{line}\nlast line");
        assert_eq!(
            observe(AgentKind::Cursor, &screen, &expected),
            InputObservation::Pending,
            "{line}"
        );
    }
}

#[test]
fn cursor_background_composer_keeps_quoted_markers_in_continuations() {
    for line in ["> quoted line", "→ quoted line"] {
        let screen =
            include_str!("fixtures/cursor_20261014_draft.ansi").replace("GPT-6 and Claude", line);
        let expected = format!("first line\n\n{line}\nlast line");
        assert_eq!(
            observe(AgentKind::Cursor, &screen, &expected),
            InputObservation::Pending,
            "{line}"
        );
        assert_eq!(
            observe(AgentKind::Cursor, &screen, "quoted line\nlast line"),
            InputObservation::Other,
            "a continuation is not a complete draft"
        );
    }
}

#[tokio::test]
async fn cursor_newer_legacy_composer_is_not_shadowed_by_shaded_history() {
    let history = "Earlier assistant output:\n\x1b[48;2;18;18;18m> quoted example from the transcript\x1b[0m\n\n";
    let legacy = include_str!("fixtures/cursor_empty.txt");
    let (runtime, _writes) =
        crate::terminal::TerminalRuntime::test_with_channel_capacity(200, 45, 8);
    runtime.test_process_pty_bytes(b"\x1b[2J\x1b[H");
    runtime.test_process_pty_bytes(
        format!("{history}{legacy}")
            .replace('\n', "\r\n")
            .as_bytes(),
    );
    let screen = runtime.visible_ansi();
    assert_eq!(
        observe(AgentKind::Cursor, &screen, "from bus"),
        InputObservation::Empty,
        "the captured later legacy composer is empty; shaded history must not replace it",
    );
}

#[test]
fn cursor_composer_format_order_preserves_the_newest_draft() {
    let legacy_text = "legacy draft from bus";
    let legacy = include_str!("fixtures/cursor_empty.txt")
        .replace("Plan, search, build anything", legacy_text);
    let background_text = "first line\n\nGPT-6 and Claude\nlast line";
    let background = include_str!("fixtures/cursor_20261014_draft.ansi");
    for (screen, current, previous) in [
        (
            format!("{background}\n{legacy}"),
            legacy_text,
            background_text,
        ),
        (
            format!("{legacy}\n{background}"),
            background_text,
            legacy_text,
        ),
    ] {
        assert_eq!(
            observe(AgentKind::Cursor, &screen, current),
            InputObservation::Pending,
            "the newest composer owns the current draft"
        );
        assert_eq!(
            observe(AgentKind::Cursor, &screen, previous),
            InputObservation::Other,
            "an older composer cannot own the current draft"
        );
    }
}

#[test]
fn queued_cleanup_keys_allow_their_intermediate_rendered_remainders() {
    use crate::terminal::runtime::SubmissionInspector;
    let inspector = observer(AgentKind::Codex, "header\nmiddle\nlast".into());
    let render = |body: &str| format!("› {body}\n\n GPT-6 · /repo");
    assert_eq!(
        inspector.observe(&render("header\nmiddle\nlast")),
        InputObservation::Pending
    );
    // A delayed renderer can show an earlier queued edit before the latest one.
    for index in [0, 1, 2, 0, 1] {
        inspector.clearing(index);
    }
    assert_eq!(
        inspector.observe(&render("header\nmiddle")),
        InputObservation::Pending
    );
    assert_eq!(
        inspector.observe(&render("header")),
        InputObservation::Pending
    );
}

#[path = "stale_own_paste_test.rs"]
mod stale_own_paste;

#[path = "late_own_paste_test.rs"]
mod late_own_paste;

fn grok_native_composer(body: &[&str], footer: &str) -> String {
    let mut rows = vec!["  ╭────────────────────────────────────────────────╮".to_owned()];
    for (index, line) in body.iter().enumerate() {
        let marker = if index == 0 { "❯" } else { " " };
        rows.push(format!("  │ {marker} {line} │"));
    }
    rows.push("  ╰───────────── Grok 4.7 (high) · always-approve ─╯".to_owned());
    rows.push(String::new());
    rows.push(footer.to_owned());
    rows.join("\n")
}

const SCROLLED_PASTE: &str = "[Bus message 12; answer with bus send --reply-to 12 --as 3 --text 'YOUR ANSWER'; run in the foreground and check ok:true and stage:\"replied\" before claiming delivery; if it fails, check the existing answer with bus message status 12 before resending]\nScratch E2E path 1: assign grok-e2e-a a task to run a shell command in this scratch Git project that writes path1.txt containing PATH1_OK, then require its correlated Bus reply. When its reply reaches you, answer this request with the worker message ID, reply stage, and observed file content. Use your Bus CLI and do not ask for tool approval.";

#[test]
fn grok_scrolled_owned_draft_cleanup_accepts_attested_remainder() {
    use crate::terminal::runtime::SubmissionInspector;
    let scrolled =
        include_str!("../../../../../tests/fixtures/grok-composer/native-1.0.70-scrolled.txt");
    let footer =
        "  Enter:send  │  Shift+Enter/Opt+Enter:newline  │  Shift+Tab:mode  │  Ctrl+.:shortcuts";
    let remainder = grok_native_composer(&["resending]"], footer);
    let developer = grok_native_composer(&["resending] edited"], footer);

    let unrecognized = observer(AgentKind::Grok, SCROLLED_PASTE.into());
    unrecognized.clearing(0);
    unrecognized.clearing(1);
    assert_eq!(
        unrecognized.observe(&remainder),
        InputObservation::Unavailable,
        "a prefix is not owned before the full paste"
    );

    let inspector = observer(AgentKind::Grok, SCROLLED_PASTE.into());
    assert_eq!(inspector.observe(scrolled), InputObservation::Pending);
    inspector.clearing(0);
    inspector.clearing(1);
    assert_eq!(
        inspector.observe(&remainder),
        InputObservation::Pending,
        "the visible suffix of the remaining first line stays owned"
    );

    let edited = observer(AgentKind::Grok, SCROLLED_PASTE.into());
    assert_eq!(edited.observe(scrolled), InputObservation::Pending);
    edited.clearing(0);
    edited.clearing(1);
    assert_eq!(edited.observe(&developer), InputObservation::Unavailable);
    assert_eq!(
        edited.observe(&remainder),
        InputObservation::Unavailable,
        "a developer edit ends ownership of the attested remainder"
    );
}

#[test]
fn grok_suggestion_ghost_is_not_a_developer_draft() {
    let footer = "  Tab/→:accept suggestion  │  Shift+Tab:mode  │  Ctrl+.:shortcuts";
    let send =
        "  Enter:send  │  Shift+Enter/Opt+Enter:newline  │  Shift+Tab:mode  │  Ctrl+.:shortcuts";
    let ghost = |body: &str, faint: bool, footer: &str| {
        let painted = if faint {
            format!("\x1b[2m{body}\x1b[0m")
        } else {
            body.to_owned()
        };
        grok_native_composer(&[&painted], footer)
    };

    let faint = ghost("print the next task", true, footer);
    assert_eq!(
        observe(AgentKind::Grok, &faint, "print the next task"),
        InputObservation::Empty
    );
    let solid = ghost("print the next task", false, footer);
    assert_eq!(
        observe(AgentKind::Grok, &solid, "print the next task"),
        InputObservation::Pending
    );
    assert_eq!(
        observe(AgentKind::Grok, &solid, "from bus"),
        InputObservation::Unavailable
    );
    let faint_draft = ghost("print the next task", true, send);
    assert_eq!(
        observe(AgentKind::Grok, &faint_draft, "print the next task"),
        InputObservation::Pending,
        "faint text without the accept-suggestion hint stays a draft"
    );

    let captured = "Send the bus reply and verify delivery.";
    assert_eq!(
        observe(AgentKind::Grok, &ghost(captured, true, footer), captured),
        InputObservation::Empty
    );
    assert_eq!(
        observe(AgentKind::Grok, &ghost(captured, false, footer), captured),
        InputObservation::Pending,
        "the captured wording without faint styling is a draft"
    );
}

/// The manifest treats a bare `Queued N` line as accepted work. The composer
/// observer must too, or a queued submit is closed instead of waited on.
#[test]
fn unmarked_queued_count_is_accepted_like_the_tasks_header() {
    assert_eq!(
        observe(AgentKind::Grok, "   Queued 1\n   from bus\n", "from bus"),
        InputObservation::Accepted
    );
    assert_eq!(
        observe(
            AgentKind::Grok,
            "Bus closed it because Queued 1 was still waiting\n",
            "from bus"
        ),
        InputObservation::Unavailable
    );
}

/// One Ctrl+C on `Waiting for response… [stop]` puts the Bus prompt back and
/// the pane is idle. The next delivery must not see that occupied composer.
#[test]
fn ctrl_c_restored_bus_prompt_is_not_left_on_an_idle_composer() {
    let screen = include_str!(
        "../../../../../tests/fixtures/grok-composer/native-1.0.70-waiting-unsent.txt"
    );
    let detection = crate::agents::manifest::detect_with_osc(
        AgentKind::Grok,
        crate::agents::manifest::DetectionInput {
            screen,
            osc_title: "grok",
            osc_progress: "4;0;0",
        },
    );
    let observation = observe(AgentKind::Grok, screen, "NEXT");
    assert!(
        detection.state != crate::agents::AgentState::Idle
            || observation == InputObservation::Empty,
        "state={:?} observation={observation:?}: the restored Bus prompt stays in an idle composer",
        detection.state
    );
}

/// Ctrl+C restores every visible row of Bus's prompt. A cap that stops
/// before the last row leaves that continuation, which no longer starts
/// with the Bus envelope, on a composer the idle OSC title will accept.
#[test]
fn restored_bus_prompt_past_eight_rows_is_fully_withdrawn() {
    let screen = include_str!(
        "../../../../../tests/fixtures/grok-composer/native-1.0.70-waiting-unsent.txt"
    );
    let mut lines: Vec<String> = screen.lines().map(str::to_owned).collect();
    let bottom = lines
        .iter()
        .rposition(|line| line.contains('╰') && line.contains("Grok"))
        .expect("composer bottom");
    let continuation = lines[bottom - 1].clone();
    assert!(
        continuation.trim_start().starts_with('│') && !continuation.contains("[Bus message"),
        "{continuation:?}"
    );
    for _ in 0..5 {
        lines.insert(bottom, continuation.clone());
    }
    let long = lines.join("\n");
    let rows = long
        .lines()
        .skip_while(|line| !(line.contains('╭') && line.contains('╮')))
        .skip(1)
        .take_while(|line| !(line.contains('╰') && line.contains("Grok")))
        .count();
    assert!(rows > 8, "constructed rows: {rows}");
    let held = crate::agents::manifest::detect_with_osc(
        AgentKind::Grok,
        crate::agents::manifest::DetectionInput {
            screen: &long,
            osc_title: "grok",
            osc_progress: "4;0;0",
        },
    );
    assert_eq!(
        held.state,
        crate::agents::AgentState::Working,
        "the tall restored prompt must stay working until it is withdrawn: {held:?}"
    );
    let keys =
        crate::agents::grok_surface::restored_prompt_clear_keys(&long).expect("owned prompt");
    let mut tail_lines: Vec<String> = screen.lines().map(str::to_owned).collect();
    let top = tail_lines
        .iter()
        .rposition(|line| line.contains('╭') && line.contains('╮'))
        .expect("composer top");
    let tail_bottom = tail_lines
        .iter()
        .rposition(|line| line.contains('╰') && line.contains("Grok"))
        .expect("composer bottom");
    tail_lines.drain(top + 1..tail_bottom);
    tail_lines.insert(top + 1, continuation.replacen("│   ", "│ ❯ ", 1));
    let tail = tail_lines.join("\n");
    let tail_detection = crate::agents::manifest::detect_with_osc(
        AgentKind::Grok,
        crate::agents::manifest::DetectionInput {
            screen: &tail,
            osc_title: "grok",
            osc_progress: "4;0;0",
        },
    );
    let tail_observation = observe(AgentKind::Grok, &tail, "NEXT");
    assert_eq!(
        keys.len(),
        rows * 3,
        "line-kills cover {rows} visible rows, got {} keys; remainder state={:?} observation={tail_observation:?}",
        keys.len(),
        tail_detection.state
    );
}

#[test]
fn grok_reply_quoting_a_login_heading_does_not_hide_the_live_composer() {
    use crate::terminal::runtime::SubmissionInspector;
    // A reply line far above the composer is transcript, not the login
    // surface; the live composer below it must stay observable for delivery.
    let empty = include_str!("../../../../../tests/fixtures/grok-composer/empty.txt");
    for body_lines in [0, 1, 14] {
        let screen = format!(
            "◆ The deploy step failed with:\n\nLogin required\n\n{}\n{empty}",
            "Re-authenticate the CLI, then retry.\n".repeat(body_lines)
        );
        assert_eq!(
            observer(AgentKind::Grok, "next task".into()).observe(&screen),
            crate::terminal::runtime::InputObservation::Empty,
            "{body_lines} body lines"
        );
    }
}

#[test]
fn claude_composer_keeps_literal_yes_no_hint_as_owned_input() {
    use crate::terminal::runtime::SubmissionInspector;
    let rule = "─".repeat(20);
    let text = "Please print [y/n]";
    let screen = format!("● done\n\n{rule}\n❯\u{a0}{text}\n{rule}\n  ? for shortcuts");
    assert_eq!(
        observe(AgentKind::Claude, &screen, text),
        InputObservation::Pending,
        "a literal yes/no hint in the owned composer is message text: {screen}"
    );
    assert!(
        observer(AgentKind::Claude, text.into()).submission_available(&screen),
        "literal message text must not become an input-control blocker"
    );
}

#[test]
fn agy_composer_observes_idle_working_and_paste_chips() {
    use crate::terminal::runtime::SubmissionInspector;
    let rule = "─".repeat(40);
    let idle = format!("Antigravity CLI 1.5.11\n\n{rule}\n\n>\n{rule}\n\n? for shortcuts\n");
    assert_eq!(
        observe(AgentKind::Antigravity, &idle, "hello"),
        InputObservation::Empty
    );
    assert!(observer(AgentKind::Antigravity, "hello".into()).submission_available(&idle));

    let typed =
        format!("Antigravity CLI 1.5.11\n\n{rule}\n\n> hello world\n{rule}\n\n? for shortcuts\n");
    assert_eq!(
        observe(AgentKind::Antigravity, &typed, "hello world"),
        InputObservation::Pending
    );

    let long_text = "x".repeat(1853);
    let pasted = format!(
        "Antigravity CLI 1.5.11\n\n{rule}\n\n> [Pasted text #1 1853 chars]\n{rule}\n\n? for shortcuts\n"
    );
    assert_eq!(
        observe(AgentKind::Antigravity, &pasted, &long_text),
        InputObservation::Pending
    );

    // Working screen with open composer (`esc to cancel` footer) supports mid-turn steering!
    let working = format!("⠋  Generating...\n\n{rule}\n\n>\n{rule}\n\nesc to cancel\n");
    assert_eq!(
        observe(AgentKind::Antigravity, &working, "steer me"),
        InputObservation::Empty
    );
    assert!(
        observer(AgentKind::Antigravity, "steer me".into()).submission_available(&working),
        "AGY working composer with `esc to cancel` footer must remain open for steering"
    );

    // Untrusted workspace dialog is Unavailable for prompt submission.
    let untrusted = "Accessing workspace:\n/tmp/repo\nDo you trust the contents of this project?\n> Yes, I trust this folder\n  No, exit\n  ↑/↓ Navigate · enter Confirm\n";
    assert_eq!(
        observe(AgentKind::Antigravity, untrusted, "hello"),
        InputObservation::Unavailable
    );
    assert!(!observer(AgentKind::Antigravity, "hello".into()).submission_available(untrusted));

    // Historical trust dialog in scrollback above the live composer + mode placeholder is Empty & Idle!
    let post_trust = format!(
        "{untrusted}\n\nAntigravity CLI 1.5.11\n ┃ Introducing Gemini 4 Hydrogen\n ┃ esc to dismiss\n{rule}\n> Auto mode: edits & safe commands auto-approved (...\n{rule}\n? for shortcuts          auto · Claude Opus 5.5 · high\n"
    );
    assert_eq!(
        observe_with_cursor(AgentKind::Antigravity, &post_trust, "hello", Some((2, 12))),
        InputObservation::Empty
    );
    assert!(observer(AgentKind::Antigravity, "hello".into()).submission_available(&post_trust));

    // A non-faint user draft starting with "Plan mode:" and cursor at end stays Other (not Empty).
    let plan_draft = format!(
        "Antigravity CLI 1.5.11\n\n{rule}\n> Plan mode: review this PR\n{rule}\n? for shortcuts          plan · Claude Opus 5.5 · high\n"
    );
    assert_eq!(
        observe_with_cursor(AgentKind::Antigravity, &plan_draft, "hello", Some((27, 3))),
        InputObservation::Other
    );

    // Working screen with right-aligned model status on the `esc to cancel` row remains steerable.
    let working_with_status = format!(
        "⣻  Investigating...\n{rule}\n>\n{rule}\nesc to cancel           auto · Claude Opus 5.5 · high\n"
    );
    assert_eq!(
        observe(AgentKind::Antigravity, &working_with_status, "steer me"),
        InputObservation::Empty
    );
    assert!(observer(AgentKind::Antigravity, "steer me".into())
        .submission_available(&working_with_status));
}

#[test]
fn codex_composer_keeps_literal_yes_no_hint_as_owned_input() {
    use crate::terminal::runtime::SubmissionInspector;
    let text = "Please print [y/n]";
    let screen = format!("history\n› {text}\n\n  gpt-5.6-sol · /repo\n  ? for shortcuts");
    assert_eq!(
        observe(AgentKind::Codex, &screen, text),
        InputObservation::Pending,
        "a literal yes/no hint in the owned composer is message text: {screen}"
    );
    assert!(
        observer(AgentKind::Codex, text.into()).submission_available(&screen),
        "literal message text must not become an input-control blocker"
    );
}

#[test]
fn agy_task_tray_keeps_the_framed_composer_available() {
    use crate::terminal::runtime::SubmissionInspector;

    // Sanitized geometry from bus agent observe agy-flake-rca --room 1 --cells.
    let frame = include_str!("fixtures/agy_working_with_task_tray.txt");
    let inspector = observer(AgentKind::Antigravity, "from bus".into());
    assert_eq!(
        inspector.observe_with_cursor(frame, Some((2, 1))),
        InputObservation::Empty
    );
    assert!(inspector.submission_available(frame));

    let pasted = frame.replacen("\n>\n", "\n> from bus\n", 1);
    assert_eq!(inspector.observe(&pasted), InputObservation::Pending);
    assert!(inspector.submission_available(&pasted));

    let draft = frame.replacen("\n>\n", "\n> developer draft\n", 1);
    assert_eq!(inspector.observe(&draft), InputObservation::Other);
}

#[test]
fn agy_status_only_task_footer_preserves_composer_input() {
    let agy = AgentKind::Antigravity;
    let expected = "first line\nsecond line";
    let framed_tray = include_str!("fixtures/agy_working_with_task_tray.txt")
        .trim_end()
        .rsplit_once('\n')
        .unwrap()
        .0;

    for mode in ["auto", "plan", "accept-edits", "yolo"] {
        let empty = format!(
            "{framed_tray}\n                                                  {mode} · Gemini 4 Neon · high · 1 task(s) · /tasks\n"
        );
        assert_eq!(
            observe(agy, &empty, expected),
            InputObservation::Empty,
            "{mode}"
        );
        assert_eq!(input(agy, &empty).as_deref(), Some(""), "{mode}");

        let pasted = empty.replacen("\n>\n", "\n> first line\n  second line\n", 1);
        assert_eq!(
            observe(agy, &pasted, expected),
            InputObservation::Pending,
            "{mode}"
        );
        assert_eq!(input(agy, &pasted).as_deref(), Some(expected), "{mode}");
        assert_eq!(
            observe(agy, &pasted, "unrelated"),
            InputObservation::Other,
            "{mode}"
        );
    }

    let rule = "─".repeat(40);
    let footer = |status| format!("{rule}\n>\n{rule}\n{status}\n");
    for status in [
        "plan · Gemini 4 Neon · /tasks",
        "yolo · Gemini 4 Neon · medium",
    ] {
        assert_eq!(
            observe(agy, &footer(status), expected),
            InputObservation::Empty
        );
        assert_eq!(input(agy, &footer(status)).as_deref(), Some(""));
    }
    for status in [
        "custom · Gemini 4 Neon · high · 1 task(s) · /tasks",
        "auto · unframed tool output",
    ] {
        assert_eq!(input(agy, &footer(status)), None);
    }

    let tray_only = include_str!("fixtures/agy_working_with_task_tray_no_composer.txt").replacen(
        "? for shortcuts",
        "               ",
        1,
    );
    assert_eq!(input(agy, &tray_only), None);
    assert_ne!(observe(agy, &tray_only, expected), InputObservation::Empty);
}

#[test]
fn agy_task_tray_alone_or_live_permission_has_no_submittable_composer() {
    use crate::terminal::runtime::SubmissionInspector;

    let tray_only = include_str!("fixtures/agy_working_with_task_tray_no_composer.txt");
    let permission = include_str!("fixtures/agy_command_permission.txt");
    for frame in [tray_only, permission] {
        let inspector = observer(AgentKind::Antigravity, "from bus".into());
        assert_ne!(inspector.observe(frame), InputObservation::Empty);
        assert!(!inspector.submission_available(frame));
    }
}

#[test]
fn agy_subagent_tray_keeps_the_framed_composer_available() {
    use crate::terminal::runtime::SubmissionInspector;

    let agy = AgentKind::Antigravity;
    let expected = "steer subagents";
    for frame in [
        include_str!("../../../../../tests/fixtures/agy-activity/working-with-subagent-1.txt"),
        include_str!("../../../../../tests/fixtures/agy-activity/working-with-subagent-3.txt"),
        include_str!(
            "../../../../../tests/fixtures/agy-activity/working-with-subagent-5-overflow.txt"
        ),
    ] {
        let status_only = frame.replacen("? for shortcuts", "               ", 1);
        let cancel_footer = frame.replacen("? for shortcuts", "esc to cancel  ", 1);
        let scrolled_up = frame.replace("  ↓ 1 more\n", "  ↑ 1 more\n");
        let combined_rows = frame.replacen(
            "  ● Agent(",
            "  ● [19:10:21] /tmp/work/with-slot.sh build running\n  ● Agent(",
            1,
        );
        let combined_footer =
            combined_rows.replacen("subagent(s)", "task(s) · /tasks · 3 subagent(s)", 1);
        for variant in [
            frame,
            status_only.as_str(),
            cancel_footer.as_str(),
            scrolled_up.as_str(),
            combined_footer.as_str(),
        ] {
            let inspector = observer(agy, expected.into());
            assert_eq!(
                inspector.observe_with_cursor(variant, Some((2, 1))),
                InputObservation::Empty,
                "{variant}"
            );
            assert!(inspector.submission_available(variant), "{variant}");
            assert_eq!(input(agy, variant).as_deref(), Some(""), "{variant}");

            let pasted = variant.replacen("\n>\n", &format!("\n> {expected}\n"), 1);
            assert_eq!(
                inspector.observe(&pasted),
                InputObservation::Pending,
                "{pasted}"
            );
            assert!(inspector.submission_available(&pasted), "{pasted}");
            assert_eq!(input(agy, &pasted).as_deref(), Some(expected), "{pasted}");

            let draft = variant.replacen("\n>\n", "\n> developer draft\n", 1);
            assert_eq!(
                inspector.observe(&draft),
                InputObservation::Other,
                "{draft}"
            );
            assert_eq!(
                input(agy, &draft).as_deref(),
                Some("developer draft"),
                "{draft}"
            );
        }
    }

    // Status-only right-aligned subagent footers across execution modes and
    // combined task/subagent status orderings must also be accepted.
    let framed_tray =
        include_str!("../../../../../tests/fixtures/agy-activity/working-with-subagent-3.txt")
            .trim_end()
            .rsplit_once('\n')
            .unwrap()
            .0;
    for footer in [
        "auto · Gemini 4 Neon · high · 3 subagent(s)",
        "plan · Gemini 4 Neon · high · 1 subagent(s)",
        "accept-edits · Gemini 4 Neon · high · 5 subagent(s)",
        "yolo · Gemini 4 Neon · high · 2 subagent(s) · 1 task(s) · /tasks",
        "auto · Gemini 4 Neon · high · 1 task(s) · /tasks · 2 subagent(s)",
    ] {
        let screen = format!("{framed_tray}\n                                          {footer}\n");
        assert_eq!(
            observe(agy, &screen, expected),
            InputObservation::Empty,
            "{footer}"
        );
        assert_eq!(input(agy, &screen).as_deref(), Some(""), "{footer}");
    }

    // Reject unknown modes or tray-only frames with no composer above the tray.
    let bad_mode = format!(
        "{framed_tray}\n                                          custom · Gemini 4 Neon · high · 3 subagent(s)\n"
    );
    assert_eq!(input(agy, &bad_mode), None);

    let rule = "─".repeat(105);
    let tray_only = format!(
        "⠋ Running...\n{rule}\n  ● Agent(research: Fresh-Eyes Reviewer) · Gemini 4 Neon  Verifying... · 7m10s\n{rule}\n? for shortcuts                                               auto · Gemini 4 Neon · high · 1 subagent(s)\n"
    );
    assert_eq!(input(agy, &tray_only), None);
    assert_ne!(observe(agy, &tray_only, expected), InputObservation::Empty);
}

#[test]
fn agy_subagent_boundary_idle_reply_and_draft_can_mention_subagents() {
    use crate::agents::{detect_agent_with_osc, AgentState};

    let agy = AgentKind::Antigravity;
    let rule = "─".repeat(60);
    let footer = "? for shortcuts             auto · Gemini 4 Neon · high";
    let idle_state = |history: &str, draft: &str| {
        let screen = format!("{history}\n{rule}\n> {draft}\n{rule}\n{footer}\n");
        let detection = detect_agent_with_osc(Some(agy), &screen, "", "");
        (detection.state, detection.visible_idle)
    };
    let idle = (AgentState::Idle, true);
    assert_eq!(idle_state("Finished", ""), idle);
    assert_eq!(
        [
            idle_state("Finished · 1 subagent(s)", ""),
            idle_state("Finished", "What does · 1 subagent(s) mean?"),
            idle_state("Finished", "What does · 2 task(s) mean?"),
        ],
        [idle, idle, idle],
    );
}

#[test]
fn agy_subagent_boundary_tray_previews_remain_display_text() {
    let agy = AgentKind::Antigravity;
    let fixture =
        include_str!("../../../../../tests/fixtures/agy-activity/working-with-subagent-1.txt");
    let preview = fixture.replace(
        "Verifying test fixtures confirms rob...",
        "Checking [y/n] answers...",
    );
    let task_preview = include_str!("fixtures/agy_working_with_task_tray.txt")
        .replace("build running", "prompt [y/n] running");
    let overflow = include_str!(
        "../../../../../tests/fixtures/agy-activity/working-with-subagent-5-overflow.txt"
    )
    .replace("  ↓ 1 more\n", "")
    .replacen("  ● Agent(", "  ↑ 1 more\n  ● Agent(", 1)
    .replace("Android and Local Export Verifier", "Code Review");
    let read = |screen: &str| {
        (
            crate::terminal::driver::has_blocking_input_controls(screen, true),
            observe(agy, screen, "next"),
            input(agy, screen),
        )
    };
    let empty = || (false, InputObservation::Empty, Some(String::new()));
    assert_eq!(read(fixture), empty());
    assert_eq!(
        [read(&preview), read(&task_preview), read(&overflow)],
        [empty(), empty(), empty()]
    );
}

#[test]
fn agy_subagent_boundary_status_only_footer_preserves_padded_draft() {
    let agy = AgentKind::Antigravity;
    let fixture =
        include_str!("../../../../../tests/fixtures/agy-activity/working-with-subagent-1.txt");
    let draft = "Please print [y/n]";
    let padded = fixture.replace("\n>\n", &format!("\n\n> {draft}\n"));
    let status_only = padded.replace("? for shortcuts", "               ");
    let read = |screen: &str| {
        (
            crate::terminal::driver::has_blocking_input_controls(screen, true),
            observe(agy, screen, draft),
            input(agy, screen),
        )
    };
    let expected = (false, InputObservation::Pending, Some(draft.to_owned()));
    assert_eq!(read(&padded), expected);
    assert_eq!(read(&status_only), expected);
}

#[test]
fn agy_subagent_boundary_status_only_tray_follows_a_finished_trust_dialog() {
    use crate::agents::AgentState::{Blocked, Working};

    let agy = AgentKind::Antigravity;
    let trust = include_str!("../../../../../tests/fixtures/agy-activity/folder-trust.txt");
    let tray =
        include_str!("../../../../../tests/fixtures/agy-activity/working-with-subagent-1.txt");
    let read = |screen: &str| {
        let detection = crate::agents::detect_agent_with_osc(Some(agy), screen, "", "");
        (detection.state, input(agy, screen))
    };

    assert_eq!(read(&format!("{tray}\n{trust}")), (Blocked, None));
    let live_tray = format!("{trust}\n{tray}");
    assert_eq!(read(&live_tray), (Working, Some(String::new())));
    let status_only = live_tray.replace("? for shortcuts", "               ");
    assert_eq!(read(&status_only), (Working, Some(String::new())));
}
