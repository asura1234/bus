//! Composer recipient bar and its bounded picker.
use super::super::{recipients::Layout as RecipientLayout, BusUi, LocalRoom};
use super::delivery_mode::{delivery_pill, delivery_pill_width};
use super::sidebar::{message_name_color, status_name};
use super::text::provider;
use super::{Action, View, ACCENT};
use crate::messaging::model::Room;
use ratatui::layout::{Margin, Rect};
use unicode_width::UnicodeWidthStr;

impl BusUi {
    pub(super) fn recipient_bar_view(&self, view: &mut View, recipients: &RecipientLayout) {
        let Rect {
            x,
            y: composer_y,
            width,
            height: bar_height,
        } = view.recipient_bar;
        let controls_y = composer_y + u16::from(bar_height > 1);
        let pill_width = delivery_pill_width(width);
        let pill = Rect::new(x, controls_y, pill_width.min(1), 1);
        delivery_pill(view, pill, self.delivery_menu.is_some());
        let x = x + pill_width;
        let width = width.saturating_sub(pill_width);
        view.row(
            Rect::new(x, controls_y, width.min(3), 1),
            "+",
            Some(Action::Files),
            false,
            false,
        );
        let at_x = x + 3;
        let at_width = width.saturating_sub(3);
        let empty = recipients.chips.is_empty();
        let at = Rect::new(
            at_x,
            controls_y,
            if empty { at_width } else { at_width.min(3) },
            1,
        );
        view.row(at, "@", Some(Action::Recipients), false, false);
        if empty && at_width > 3 {
            let hint = Rect::new(at_x + 3, controls_y, at_width - 3, 1);
            view.row(hint, "Choose agents", None, false, true);
        }
        if bar_height == 1 {
            let mut chip_x = at_x + 3;
            let right = x + width;
            for chip in &recipients.chips {
                let available = right.saturating_sub(chip_x);
                if available == 0 {
                    break;
                }
                let color = self
                    .snapshot
                    .state
                    .agent(chip.agent)
                    .map_or(ACCENT, |agent| {
                        message_name_color(&self.snapshot.state, self.room, agent, &self.settings)
                    });
                let label_width = (chip.label.width() as u16).min(available);
                let rect = Rect::new(chip_x, controls_y, label_width, 1);
                view.row(rect, &chip.label, Some(Action::Recipients), false, false);
                view.color_last_row(rect, color);
                chip_x = chip_x.saturating_add(label_width).saturating_add(2);
            }
            return;
        }
        for chip in &recipients.chips {
            if chip.rect.y < self.recipient_scroll
                || chip.rect.bottom() > self.recipient_scroll + bar_height
            {
                continue;
            }
            let rect = Rect::new(
                x + chip.rect.x,
                composer_y + chip.rect.y - self.recipient_scroll,
                chip.rect.width,
                3,
            );
            let color = self
                .snapshot
                .state
                .agent(chip.agent)
                .map_or(ACCENT, |agent| {
                    message_name_color(&self.snapshot.state, self.room, agent, &self.settings)
                });
            view.recipient_chips.push((rect, color));
            let label_rect = Rect::new(rect.x + 2, rect.y + 1, rect.width.saturating_sub(4), 1);
            view.row(label_rect, &chip.label, None, false, false);
            view.color_last_row(label_rect, color);
            view.hit(rect, Action::Recipients);
        }
    }

    pub(super) fn clamp_recipient_index(&mut self) {
        // The highlight is shared by room views; a room switch or roster
        // shrink must never leave the viewport starting beyond its entries.
        if let (Some(room), Some(index)) = (self.room, &mut self.recipient_index) {
            *index = (*index).min(self.snapshot.state.room_recipients(room).count());
        }
    }

    pub(super) fn recipient_menu_view(&self, view: &mut View, room: &Room, local: &LocalRoom) {
        if !self.recipient_menu {
            return;
        }
        let agents: Vec<_> = self.snapshot.state.room_recipients(room.id).collect();
        let entries = agents.len().saturating_add(1);
        let above = view.composer_box.y.saturating_sub(1);
        let wanted = entries.saturating_add(2);
        // Prefer the scrollable space above the composer whenever at least one
        // framed choice fits. When falling back over the composer, keep its
        // top border and any inner banner uncovered when room remains.
        let (bottom, available) = if usize::from(above) >= wanted.min(3) {
            (view.composer_box.y, above)
        } else {
            let below_banner = view
                .composer_box
                .bottom()
                .saturating_sub(view.recipient_bar.y);
            let available = if below_banner >= 3 {
                below_banner
            } else {
                view.composer_box.bottom()
            };
            (view.composer_box.bottom(), available)
        };
        let height = wanted.min(usize::from(available)) as u16;
        let menu = Rect::new(
            view.composer_box.x,
            bottom.saturating_sub(height),
            view.composer_box.width,
            height,
        );
        let body = menu.inner(Margin::new(1, 1));
        if body.is_empty() {
            return;
        }
        let selected = self.recipient_index.map(|index| index.min(agents.len()));
        let start = selected
            .unwrap_or(0)
            .saturating_sub(usize::from(body.height.saturating_sub(1)))
            .min(entries.saturating_sub(usize::from(body.height)));
        let members: Vec<_> = agents.iter().filter(|a| a.room_id == room.id).collect();
        let all = !members.is_empty() && members.iter().all(|a| local.recipients.contains(&a.id));
        let labels = std::iter::once((format!("[{}] All", if all { "x" } else { " " }), None))
            .chain(agents.iter().map(|agent| {
                (
                    format!(
                        "[{}] {}  {}  {}",
                        if local.composer_recipients().any(|id| id == agent.id) {
                            "x"
                        } else {
                            " "
                        },
                        agent.name,
                        provider(agent.provider),
                        status_name(agent.shown_status())
                    ),
                    Some(agent.id),
                )
            }));
        view.begin_picker(menu);
        for (index, (label, id)) in labels
            .enumerate()
            .skip(start)
            .take(usize::from(body.height))
        {
            view.overlay_row(
                Rect::new(body.x, body.y + (index - start) as u16, body.width, 1),
                label,
                Some(Action::Recipient(id)),
                selected == Some(index),
            );
        }
    }
}
