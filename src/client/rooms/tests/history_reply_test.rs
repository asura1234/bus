use super::*;
use crossterm::event::{MouseButton, MouseEventKind};

fn render_buffer(ui: &mut BusUi, cols: u16, rows: u16) -> ratatui::buffer::Buffer {
    ui.compute_view(cols, rows);
    let mut buffer = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, cols, rows));
    ui.render(&mut buffer);
    buffer
}

fn assert_clean_top_border_and_inner_banner(
    ui: &BusUi,
    buffer: &ratatui::buffer::Buffer,
    expected_prefix: &str,
    context: &str,
) {
    let box_rect = ui.view.composer_box;
    assert!(
        box_rect.width >= 4 && box_rect.height >= 4,
        "{context}: composer box too small: {box_rect:?}"
    );
    let top = box_rect.y;
    let left = box_rect.x;
    let right = box_rect.right() - 1;
    assert_eq!(buffer[(left, top)].symbol(), "┌", "{context}: top-left");
    assert_eq!(buffer[(right, top)].symbol(), "┐", "{context}: top-right");
    assert_eq!(
        buffer[(left, top)].fg,
        render::ACCENT,
        "{context}: top-left color"
    );
    assert_eq!(
        buffer[(right, top)].fg,
        render::ACCENT,
        "{context}: top-right color"
    );
    for x in left + 1..right {
        assert_eq!(
            buffer[(x, top)].symbol(),
            "─",
            "{context}: text mixed into top border at x={x}"
        );
        assert_eq!(
            buffer[(x, top)].fg,
            render::ACCENT,
            "{context}: top border color"
        );
    }

    let banner_y = top + 1;
    assert!(
        banner_y > top && banner_y < ui.view.recipient_bar.y,
        "{context}: banner row {banner_y} must sit strictly between top border {top} and recipient bar {}",
        ui.view.recipient_bar.y
    );
    assert_eq!(
        buffer[(left, banner_y)].symbol(),
        "│",
        "{context}: banner left border"
    );
    assert_eq!(
        buffer[(right, banner_y)].symbol(),
        "│",
        "{context}: banner right border"
    );
    assert_eq!(
        buffer[(left, banner_y)].fg,
        render::ACCENT,
        "{context}: banner left color"
    );
    assert_eq!(
        buffer[(right, banner_y)].fg,
        render::ACCENT,
        "{context}: banner right color"
    );
    let inner: String = (left + 1..right)
        .map(|x| buffer[(x, banner_y)].symbol())
        .collect();
    assert!(
        inner.contains(expected_prefix),
        "{context}: expected inner banner row to contain {expected_prefix:?}, got {inner:?}"
    );
}

#[test]
fn history_reply_labels_only_agent_messages_and_selects_the_sender() {
    let (mut ui, room, sender) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let state = &mut snapshot.state;
    let other = state
        .create_agent(room, "other", Provider::Codex, "/project".into(), None)
        .unwrap();
    state.set_draft_recipients(room, [other]).unwrap();
    state.set_draft_text(room, "developer message").unwrap();
    state.submit_draft(room, 1).unwrap();
    state
        .post_bus_notice(room, None, "system message".into(), 2)
        .unwrap();
    let source = state
        .post_to_developer(room, sender, "agent message".into(), vec![], 3)
        .unwrap();
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.open_room(room);
    ui.locals.get_mut(&room).unwrap().recipients = [other].into();
    let screen = room_screen(&mut ui, 110, 36);
    let normal_box = ui.view.composer_box;
    let normal_bar = ui.view.recipient_bar;
    let normal_editor = ui.view.composer;
    assert_eq!(screen.matches("[Reply]").count(), 1, "{screen}");
    let button = ui
        .view
        .hits
        .iter()
        .find(|hit| hit.action == render::Action::Reply(source, sender))
        .expect("reply button")
        .rect;
    let (column, row) = (button.x, button.y);
    // The surrounding history row is selectable. Only the label starts a reply.
    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        column + 7,
        row,
    );
    mouse(
        &mut ui,
        MouseEventKind::Up(MouseButton::Left),
        column + 7,
        row,
    );
    assert!(ui.locals[&room].recipients.contains(&other));
    mouse(
        &mut ui,
        MouseEventKind::Down(MouseButton::Left),
        column,
        row,
    );
    mouse(&mut ui, MouseEventKind::Up(MouseButton::Left), column, row);
    assert_eq!(
        ui.locals[&room].composer_recipients().collect::<Vec<_>>(),
        vec![sender]
    );
    let banner = format!("Reply to message #{} (Esc to cancel)", source.0);
    let buffer = render_buffer(&mut ui, 110, 36);
    assert_clean_top_border_and_inner_banner(&ui, &buffer, &banner, "active reply");
    assert_eq!(
        ui.view.composer_box.height,
        normal_box.height + 1,
        "banner reserves one dedicated row inside composer_box"
    );
    assert_eq!(ui.view.recipient_bar, normal_bar);
    assert_eq!(ui.view.composer, normal_editor);

    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!room_screen(&mut ui, 110, 36).contains(&banner));
    assert!(ui.locals[&room].recipients.contains(&other));
    assert_eq!(ui.view.composer_box, normal_box);
    assert_eq!(ui.view.recipient_bar, normal_bar);
    assert_eq!(ui.view.composer, normal_editor);
}

#[test]
fn reply_banner_renders_inside_clean_border_across_sizes_and_menus() {
    let (mut ui, room, sender) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let source = snapshot
        .state
        .post_to_developer(room, sender, "agent message".into(), vec![], 3)
        .unwrap();
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.open_room(room);
    ui.action(render::Action::Reply(source, sender));

    let full_banner = format!("Reply to message #{} (Esc to cancel)", source.0);
    let short_prefix = format!("Reply to message #{}", source.0);

    for (cols, rows, size, draft_lines, expected) in [
        (110, 36, ComposerSize::Auto, 1, full_banner.as_str()),
        (110, 36, ComposerSize::Compact, 80, full_banner.as_str()),
        (110, 36, ComposerSize::Full, 80, full_banner.as_str()),
        (60, 12, ComposerSize::Compact, 1, short_prefix.as_str()),
        (60, 12, ComposerSize::Auto, 80, short_prefix.as_str()),
        (60, 12, ComposerSize::Full, 80, short_prefix.as_str()),
        (45, 24, ComposerSize::Auto, 1, short_prefix.as_str()),
    ] {
        {
            let local = ui.locals.get_mut(&room).unwrap();
            local.composer_size = size;
            local.text = editor::Editor::new("draft\n".repeat(draft_lines));
        }
        let context = format!("{cols}x{rows} {size:?} lines={draft_lines}");
        let buffer = render_buffer(&mut ui, cols, rows);
        assert_clean_top_border_and_inner_banner(&ui, &buffer, expected, &context);
        let editor = composer_rect(&ui);
        let left = ui.view.composer_box.x;
        let right = ui.view.composer_box.right() - 1;
        let bottom = ui.view.composer_box.bottom() - 1;
        assert_eq!(bottom, rows - 1, "{context}: bottom border on last row");
        assert_eq!(buffer[(left, editor.y - 1)].symbol(), "├", "{context}");
        assert_eq!(buffer[(right, editor.y - 1)].symbol(), "┤", "{context}");
        assert_eq!(buffer[(left, bottom)].symbol(), "└", "{context}");
        assert_eq!(buffer[(right, bottom)].symbol(), "┘", "{context}");
    }

    // Recipient and delivery popups position above the expanded composer box
    // without overlapping its green top border or inner reply banner.
    {
        let local = ui.locals.get_mut(&room).unwrap();
        local.composer_size = ComposerSize::Auto;
        local.text = editor::Editor::new(String::new());
    }
    key(&mut ui, KeyCode::Char('p'), KeyModifiers::CONTROL);
    let buffer = render_buffer(&mut ui, 110, 36);
    assert!(
        ui.view.picker.bottom() <= ui.view.composer_box.y,
        "recipient menu {:?} must stay above composer box {:?}",
        ui.view.picker,
        ui.view.composer_box
    );
    assert_clean_top_border_and_inner_banner(&ui, &buffer, &full_banner, "with recipient menu");
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);

    key(&mut ui, KeyCode::F(4), KeyModifiers::NONE);
    let buffer = render_buffer(&mut ui, 110, 36);
    assert!(
        ui.view.picker.bottom() <= ui.view.composer_box.y,
        "delivery menu {:?} must stay above composer box {:?}",
        ui.view.picker,
        ui.view.composer_box
    );
    assert_clean_top_border_and_inner_banner(&ui, &buffer, &full_banner, "with delivery menu");
}

#[test]
fn reply_keeps_typed_draft_visible_at_eight_rows() {
    let (mut ui, room, sender) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let source = snapshot
        .state
        .post_to_developer(room, sender, "Original".into(), vec![], 3)
        .unwrap();
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.open_room(room);
    ui.locals.get_mut(&room).unwrap().recipients.insert(sender);

    ui.action(render::Action::Reply(source, sender));
    for character in "visible-reply".chars() {
        key(&mut ui, KeyCode::Char(character), KeyModifiers::NONE);
    }
    let buffer = render_buffer(&mut ui, 80, 8);
    let active = room_screen(&mut ui, 80, 8);
    let editor = ui.view.composer;
    let caret = ui.view.cursor.is_some();
    let full_banner = format!("Reply to message #{} (Esc to cancel)", source.0);
    assert_clean_top_border_and_inner_banner(&ui, &buffer, &full_banner, "80x8 active reply");
    assert_eq!(ui.locals[&room].text.text, "visible-reply");
    assert!(
        editor.height >= 1 && active.contains("visible-reply") && caret,
        "typed reply and caret must be visible; active editor {editor:?}, caret={caret}, active={active:?}"
    );

    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    let canceled = room_screen(&mut ui, 80, 8);
    assert!(canceled.contains("visible-reply"));
    assert!(ui.view.cursor.is_some());
}

#[test]
fn attachment_hover_keeps_top_border_and_reply_banner_clean_at_45x25() {
    let (mut ui, room, sender) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let source = snapshot
        .state
        .post_to_developer(room, sender, "Original".into(), vec![], 3)
        .unwrap();
    // Nine wrapped lines at 45x25 (main width 30, editor width 26): 230 ASCII cells.
    let path = std::path::PathBuf::from(format!("/tmp/{}/tail-marker.md", "a".repeat(210)));
    assert_eq!(render::wrap(&path.to_string_lossy(), 26).len(), 9);
    snapshot.state.attach_file(room, path.clone()).unwrap();
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.open_room(room);
    ui.locals.get_mut(&room).unwrap().recipients.insert(sender);

    // Before reply: hover the attachment chip and confirm detail text renders cleanly above the border.
    ui.compute_view(45, 25);
    let chip = ui
        .view
        .hits
        .iter()
        .find(|hit| matches!(&hit.action, render::Action::RemoveFile(p) if p == &path))
        .expect("attachment chip before reply")
        .rect;
    mouse(&mut ui, MouseEventKind::Moved, chip.x, chip.y);
    let before = room_screen(&mut ui, 45, 25);
    assert!(before.contains("tail-marker.md"), "{before}");

    // During reply: hovering the same nine-line path must never overwrite the
    // green top border or the inner reply banner.
    ui.action(render::Action::Reply(source, sender));
    ui.compute_view(45, 25);
    let chip = ui
        .view
        .hits
        .iter()
        .find(|hit| matches!(&hit.action, render::Action::RemoveFile(p) if p == &path))
        .expect("attachment chip during reply")
        .rect;
    mouse(&mut ui, MouseEventKind::Moved, chip.x, chip.y);
    let buffer = render_buffer(&mut ui, 45, 25);
    let short_prefix = format!("Reply to message #{}", source.0);
    assert_clean_top_border_and_inner_banner(
        &ui,
        &buffer,
        &short_prefix,
        "45x25 nine-line hover during reply",
    );
    let during = room_screen(&mut ui, 45, 25);
    assert!(during.contains("tail-marker.md"), "{during}");

    // Full-height composer fallback must also keep top border and reply banner intact.
    ui.locals.get_mut(&room).unwrap().composer_size = ComposerSize::Full;
    let buffer = render_buffer(&mut ui, 45, 25);
    assert_clean_top_border_and_inner_banner(
        &ui,
        &buffer,
        &short_prefix,
        "45x25 full-height hover during reply",
    );
}

#[test]
fn recipient_picker_keeps_top_border_and_reply_banner_clean_at_80x16_with_seven_agents() {
    let (mut ui, room, sender) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    for index in 1..7 {
        snapshot
            .state
            .create_agent(
                room,
                &format!("peer-{index}"),
                Provider::ClaudeCode,
                "/project".into(),
                None,
            )
            .unwrap();
    }
    let source = snapshot
        .state
        .post_to_developer(room, sender, "Original".into(), vec![], 3)
        .unwrap();
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.open_room(room);
    ui.locals.get_mut(&room).unwrap().recipients.insert(sender);

    ui.action(render::Action::Reply(source, sender));
    key(&mut ui, KeyCode::Char('p'), KeyModifiers::CONTROL);
    let buffer = render_buffer(&mut ui, 80, 16);
    let full_banner = format!("Reply to message #{} (Esc to cancel)", source.0);
    assert!(
        ui.view.picker.bottom() <= ui.view.composer_box.y,
        "picker {:?} must sit above composer box {:?}",
        ui.view.picker,
        ui.view.composer_box
    );
    assert!(
        ui.view
            .hits
            .iter()
            .any(|hit| matches!(hit.action, render::Action::Recipient(_))),
        "picker must retain visible scrollable choices"
    );
    assert_clean_top_border_and_inner_banner(
        &ui,
        &buffer,
        &full_banner,
        "80x16 seven-agent picker during reply",
    );

    // Full-composer fallback (no space above box) must still keep top border and reply banner uncovered.
    ui.locals.get_mut(&room).unwrap().composer_size = ComposerSize::Full;
    let buffer = render_buffer(&mut ui, 80, 16);
    assert!(
        ui.view.picker.y >= ui.view.recipient_bar.y,
        "fallback picker {:?} must start at or below recipient bar {:?}",
        ui.view.picker,
        ui.view.recipient_bar
    );
    assert_clean_top_border_and_inner_banner(
        &ui,
        &buffer,
        &full_banner,
        "80x16 full-composer picker fallback during reply",
    );
}

#[test]
fn attached_reply_keeps_draft_and_caret_visible_in_eight_rows() {
    let (mut ui, room, sender) = fixture();
    let mut snapshot = (*ui.snapshot).clone();
    let source = snapshot
        .state
        .post_to_developer(room, sender, "Source message".into(), vec![], 3)
        .unwrap();
    snapshot
        .state
        .attach_file(room, "/tmp/evidence.txt".into())
        .unwrap();
    snapshot.revision += 1;
    ui.receive_snapshot(Arc::new(snapshot));
    ui.open_room(room);
    ui.locals.get_mut(&room).unwrap().recipients.insert(sender);

    for character in "my reply".chars() {
        key(&mut ui, KeyCode::Char(character), KeyModifiers::NONE);
    }
    let before_reply = room_screen(&mut ui, 80, 8);
    assert!(before_reply.contains("my reply") && before_reply.contains("evidence.txt"));
    assert!(ui.view.cursor.is_some());

    ui.action(render::Action::Reply(source, sender));
    let taller = room_screen(&mut ui, 80, 9);
    assert!(taller.contains("my reply") && taller.contains("evidence.txt"));
    assert!(ui.view.cursor.is_some());

    let buffer = render_buffer(&mut ui, 80, 8);
    let short = room_screen(&mut ui, 80, 8);
    let full_banner = format!("Reply to message #{} (Esc to cancel)", source.0);
    assert_clean_top_border_and_inner_banner(
        &ui,
        &buffer,
        &full_banner,
        "80x8 attached active reply",
    );
    assert!(short.contains("evidence.txt"));
    assert!(
        short.contains("author"),
        "inline recipient label stays visible: {short:?}"
    );
    assert_eq!(ui.locals[&room].text.text, "my reply");
    assert!(
        ui.view.composer.height >= 1 && short.contains("my reply") && ui.view.cursor.is_some(),
        "attached reply text and caret must be visible at 80x8; editor={:?}, cursor={:?}, screen={short:?}",
        ui.view.composer,
        ui.view.cursor
    );
}
