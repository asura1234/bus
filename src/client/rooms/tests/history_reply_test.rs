use super::*;
use crossterm::event::{MouseButton, MouseEventKind};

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
    let title = format!("Replying to #{}", source.0);
    assert!(room_screen(&mut ui, 110, 36).contains(&title));
    key(&mut ui, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!room_screen(&mut ui, 110, 36).contains(&title));
    assert!(ui.locals[&room].recipients.contains(&other));
}
