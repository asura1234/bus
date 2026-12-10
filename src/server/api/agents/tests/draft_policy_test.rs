use super::*;

fn inspector(kind: AgentKind) -> PreservingComposer {
    PreservingComposer::new(
        kind,
        "from bus".into(),
        std::path::PathBuf::from("unused-policy-test"),
        vec![
            Bytes::from_static(b"\x13"),
            Bytes::from_static(b"\x07"),
            Bytes::from_static(b"\x7f"),
        ],
    )
}

fn screen(kind: AgentKind, draft: &str) -> String {
    match kind {
        AgentKind::Claude => format!("────────────────\n❯ {draft}\n────────────────"),
        AgentKind::Codex => format!("› {draft}\n\nGPT-6.1 · /workspace\n? for shortcuts"),
        AgentKind::Cursor => format!(" > {draft}\n / commands · @ files"),
        _ => unreachable!(),
    }
}

#[test]
fn claude_aborted_paste_cleanup_refuses_a_different_chip() {
    let mut matcher = AbortedMatcher::new("Bus prompt\nline one\nline two".into());
    let kind = AgentKind::Claude;
    let returned = screen(kind, "[Pasted text #1 +2 lines]");
    let replacement = screen(kind, "[Pasted text #2 +2 lines]");
    assert_eq!(
        matcher.observe(kind, &returned, None, false, true),
        InputObservation::Pending
    );
    assert_eq!(
        matcher.observe(kind, &replacement, None, false, true),
        InputObservation::Other
    );
}

#[test]
fn claude_aborted_image_cleanup_pins_the_remaining_chips() {
    let kind = AgentKind::Claude;
    let returned = screen(kind, "[Image #7] [Image #8]caption");
    let remainder = screen(kind, "[Image #8]caption");
    let replacement = screen(kind, "[Image #9]caption");
    let mut matcher = AbortedMatcher::new("/tmp/first.png\n/tmp/second.png\ncaption".into());
    assert_eq!(
        matcher.observe(kind, &returned, None, false, false),
        InputObservation::Other
    );
    assert_eq!(
        matcher.observe(kind, &returned, None, false, true),
        InputObservation::Pending
    );
    let progress = matcher.progress;
    assert_eq!(
        matcher.observe(kind, &remainder, None, false, true),
        InputObservation::Pending
    );
    assert!(matcher.progress > progress);
    for (frame, unedited) in [(&returned, true), (&replacement, true), (&remainder, false)] {
        assert_eq!(
            matcher.observe(kind, frame, None, false, unedited),
            InputObservation::Other
        );
    }
}

#[test]
fn claude_aborted_framed_text_chip_accounts_for_lifted_images() {
    let kind = AgentKind::Claude;
    let payload = "[Bus message 6 from peer]\n\"/tmp/first.png\"\nline one\nline two";
    let returned = screen(kind, "[Image #7][Pasted text #3 +4 lines]");
    let mut matcher = AbortedMatcher::new(payload.into());
    for (frame, unedited) in [
        (returned.clone(), false),
        (
            screen(kind, "[Image #7] [Image #8][Pasted text #3 +4 lines]"),
            true,
        ),
        (screen(kind, "[Image #7][Pasted text #3 +5 lines]"), true),
    ] {
        assert_eq!(
            matcher.observe(kind, &frame, None, false, unedited),
            InputObservation::Other,
            "{frame}"
        );
    }
    assert_eq!(
        matcher.observe(kind, &returned, None, false, true),
        InputObservation::Pending
    );
    assert_eq!(
        matcher.observe(
            kind,
            &screen(kind, "[Pasted text #3 +4 lines]"),
            None,
            false,
            true
        ),
        InputObservation::Pending
    );
    assert_eq!(
        matcher.observe(
            kind,
            &screen(kind, "[Pasted text #4 +4 lines]"),
            None,
            false,
            true
        ),
        InputObservation::Other
    );
}

#[test]
fn claude_aborted_paste_frame_requires_the_whole_unedited_return() {
    let payload = "Bus prompt\nline two";
    let framed =
        format!("<pasted_content id=\"123abc\">\n{payload}\n</pasted_content id=\"123abc\">");
    let kind = AgentKind::Claude;
    for (body, unedited) in [
        (framed.clone(), false),
        (format!("{framed}\ndeveloper draft"), true),
        (
            framed.replace("/pasted_content id=\"123abc", "/pasted_content id=\"123def"),
            true,
        ),
        (framed.replace("line two", "edited line two"), true),
    ] {
        assert_eq!(
            AbortedMatcher::new(payload.into()).observe(
                kind,
                &screen(kind, &body),
                None,
                false,
                unedited
            ),
            InputObservation::Other
        );
    }
}

#[test]
fn each_supported_provider_selects_its_verified_draft_preservation_path() {
    for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor] {
        let observer = inspector(kind);
        assert!(observer.draft_preservation(&screen(kind, "")).is_none());
        let plain = observer
            .draft_preservation(&screen(kind, "unsent plain text"))
            .unwrap();
        match (kind, plain) {
            (
                AgentKind::Claude,
                DraftPreservation::Native {
                    key, visible_draft, ..
                },
            ) => {
                assert_eq!(key.as_ref(), b"\x13");
                assert_eq!(visible_draft, "unsent plain text");
            }
            (
                AgentKind::Codex | AgentKind::Cursor,
                DraftPreservation::Editor { key, backspace, .. },
            ) => {
                assert_eq!(key.as_ref(), b"\x07");
                assert_eq!(backspace.as_ref(), b"\x7f");
            }
            _ => panic!("wrong preservation path for {kind:?}"),
        }
        for opaque in [
            "[Image #138] draft",
            "[Pasted text #147 +20 lines]",
            "[Pasted Content 2048 chars]",
        ] {
            let chosen = observer
                .draft_preservation(&screen(kind, opaque))
                .expect("non-empty composer always preserves or copies without blocking");
            if kind == AgentKind::Claude {
                assert!(matches!(chosen, DraftPreservation::Native { .. }));
            } else {
                assert!(
                    matches!(
                        chosen,
                        DraftPreservation::Copy {
                            restore_bytes: None,
                            ..
                        }
                    ),
                    "{kind:?}: {opaque}"
                );
            }
        }
    }
}

#[test]
fn claude_accepted_suggestion_with_cursor_at_start_is_preserved() {
    let observer = inspector(AgentKind::Claude);
    let accepted = screen(AgentKind::Claude, "Try \"fix typecheck errors\"");
    // Tab accepts the native suggestion into a real draft; Ctrl+A then moves
    // its cursor back to the first content cell. Literal text reaches the
    // same state and must receive the same preservation treatment.
    assert_eq!(
        observer.observe_with_cursor(&accepted, Some((2, 1))),
        InputObservation::Other
    );
    assert!(observer
        .draft_preservation_with_cursor(&accepted, Some((2, 1)))
        .is_some());
    assert_eq!(
        observer.observe_with_launch(&accepted, Some((2, 1)), true),
        InputObservation::Empty
    );
    assert!(observer
        .draft_preservation_since_launch(&accepted, Some((2, 1)), true)
        .is_none());
}

#[test]
fn claude_draft_defers_when_native_stash_is_unavailable() {
    let observer = inspector(AgentKind::Claude);
    let occupied_slot = format!(
        "{}\n› stashed",
        screen(AgentKind::Claude, "new developer draft")
    );
    assert!(observer.draft_preservation(&occupied_slot).is_none());
    let unconfigured = PreservingComposer::new(
        AgentKind::Claude,
        "from bus".into(),
        "unused".into(),
        Vec::new(),
    );
    assert!(unconfigured
        .draft_preservation(&screen(AgentKind::Claude, "developer draft"))
        .is_none());
    for kind in [AgentKind::Codex, AgentKind::Cursor] {
        let observer =
            PreservingComposer::new(kind, "from bus".into(), "unused".into(), Vec::new());
        assert!(matches!(
            observer.draft_preservation(&screen(kind, "developer draft")),
            Some(DraftPreservation::Copy {
                restore_bytes: Some(_),
                ..
            })
        ));
    }
}

#[test]
fn native_restore_requires_the_same_rich_draft_and_a_consumed_stash_slot() {
    let observer = inspector(AgentKind::Claude);
    let saved = screen(
        AgentKind::Claude,
        "[Image #138] [Pasted text #147 +20 lines]",
    );
    assert!(observer.draft_preservation(&saved).is_some());
    assert!(observer.native_draft_restored(&saved));
    assert!(
        !observer.native_draft_restored(&screen(AgentKind::Claude, "[Image #138] developer edit"))
    );
    assert!(!observer.native_draft_restored(&format!("{saved}\n› stashed")));
    assert!(!observer.native_draft_restored(&screen(AgentKind::Claude, "")));
}

#[test]
fn only_a_marker_at_the_live_composer_end_authorizes_sentinel_deletion() {
    let marker = "__BUS_DRAFT_END_cafe__";
    for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor] {
        let observer = inspector(kind);
        assert!(
            observer.restoration_marker_visible(&screen(kind, &format!("draft {marker}")), marker)
        );
        assert!(!observer.restoration_marker_visible(
            &screen(kind, &format!("{marker} developer edit")),
            marker
        ));
        assert!(!observer.restoration_marker_visible(
            &format!("old transcript {marker}\n{}", screen(kind, "draft")),
            marker
        ));
    }
}

#[test]
fn invisible_whitespace_is_preserved_but_a_footer_cursor_is_not_a_draft() {
    for kind in [AgentKind::Claude, AgentKind::Codex, AgentKind::Cursor] {
        let row = u16::from(kind == AgentKind::Claude);
        let observer = inspector(kind);
        let empty = screen(kind, "");
        assert!(observer
            .draft_preservation_with_cursor(&empty, Some((5, row)))
            .is_some());
        assert!(observer
            .draft_preservation_with_cursor(&empty, Some((2, row)))
            .is_none());
        assert!(!invisible_content(kind, &empty, Some((30, row + 2))));
    }
}

#[test]
fn codex_0_166_shortcuts_cursor_is_outside_a_compact_composer() {
    let screen = "›\n  ← for agents · ? for shortcuts\n";
    assert!(!invisible_content(AgentKind::Codex, screen, Some((5, 1))));
    assert!(invisible_content(AgentKind::Codex, screen, Some((5, 0))));
}
