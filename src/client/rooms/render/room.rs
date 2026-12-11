//! Room history, composer, search and recipient views.
use super::super::{
    chat_search::{find_matches, ChatSearch},
    history::{History, Line, SearchAnchor, Tone},
    links::{visible_links, Candidate},
    recipients::Layout as RecipientLayout,
    selection::{anchor_history_selection, restore_history_selection, Region},
    thumbnails::Placement,
    BusUi, ComposerSize, LocalRoom,
};
use super::delivery_mode::delivery_pill_width;
use super::dialogs::{search_panel, SEARCH_BOX_HEIGHT};
use super::sidebar::message_name_color;
use super::text::{display, wrap};
use super::{Action, View, ACCENT, GREY};
use crate::messaging::model::{BusState, Room, RoomHistoryFilters, RoomId};
use ratatui::{
    layout::Rect,
    style::{Color, Style},
};
use std::{path::PathBuf, sync::Arc};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Background of chat-search matches, and of the selected match.
const SEARCH_MATCH: Color = Color::Rgb(150, 125, 60);
const SEARCH_CURRENT: Color = Color::Rgb(240, 190, 70);

/// One blank cell between the composer border and the toolbar controls.
const TOOLBAR_LEFT_MARGIN: u16 = 1;

/// Geometry reserved before painting the room's history and draft.
#[derive(Clone, Copy)]
struct RoomLayout {
    x: u16,
    width: u16,
    composer_y: u16,
    bar_height: u16,
    text_height: u16,
    max_height: u16,
}

impl BusUi {
    pub(super) fn room_view(&mut self, view: &mut View, main: Rect) {
        self.clamp_recipient_index();
        let Some(room) = self.room.and_then(|id| self.snapshot.state.room(id)) else {
            view.lines(
                Rect::new(main.x + 2, 2, main.width.saturating_sub(4), 3),
                "No rooms. Click ROOMS + or press Ctrl+Shift+R to add one.",
                None,
                true,
            );
            return;
        };
        let room_id = room.id;
        self.refresh_history_search_cache(room_id);
        let (Some(room), Some(local)) =
            (self.snapshot.state.room(room_id), self.locals.get(&room_id))
        else {
            return;
        };
        let width = main.width.saturating_sub(4);
        let files = self.draft_files(room);
        let banner = self.composer_banner(room_id);
        let recipients = self.recipient_layout(local, width.saturating_sub(TOOLBAR_LEFT_MARGIN));
        let layout = self.composer_layout(
            view,
            main,
            local,
            &recipients,
            u16::from(!banner.is_empty()),
            !files.is_empty(),
        );
        self.recipient_scroll = self.recipient_scroll.min(view.recipient_max_scroll);
        let filters = self.effective_history_filters(room.id).unwrap_or_default();
        let history_y = self.room_header(view, main, room, layout, filters);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |duration| duration.as_millis() as u64);
        let search_anchor = SearchAnchor::capture(
            &self.history,
            &self.snapshot.state,
            self.chat_search
                .as_ref()
                .filter(|search| !search.jump_to_newest)
                .map(|search| search.current),
            &self.view.search_matches,
            usize::from(self.view.history.height),
            self.main_scroll,
        );
        let visible_anchor = self.visible_history_anchor();
        let selection = anchor_history_selection(&self.history, self.history_selection);
        let searching = self
            .chat_search
            .as_ref()
            .is_some_and(|search| !search.query.is_empty());
        if self.history_follow_tail
            && !searching
            && filters == RoomHistoryFilters::default()
            && width != self.view.history_text.width
        {
            self.history.reset_unfiltered_tail(room.id);
        }
        // A page that fits the viewport can be at both the top and the tail.
        // Loading older records must remain possible in that state.
        if searching || self.main_scroll < 80 {
            self.history.load_older();
        }
        let (snapshot, submissions) = self.history_projection();
        Self::request_room_history(
            &mut self.history,
            &mut self.thumbnails,
            snapshot,
            room.id,
            width,
            now,
            filters,
            submissions,
        );
        if let Some(anchor) = visible_anchor {
            if let Some(index) = self.history.index_of(anchor) {
                self.main_scroll = index;
            }
        }
        if let Some(selection) = selection {
            self.history_selection = restore_history_selection(&self.history, selection);
            if self.history_selection.is_none() {
                self.pressed_link = None;
                if self.drag == Some(Region::History) {
                    self.drag = None;
                }
            }
        }
        let content = self.history.cached();
        view.history = Rect::new(
            main.x,
            history_y,
            main.width,
            view.composer_box.y.saturating_sub(history_y),
        );
        history_search_view(
            &self.history,
            &self.snapshot.state,
            &mut self.chat_search,
            search_anchor,
            view,
            layout.x,
            width,
            &mut self.main_scroll,
            &mut self.history_follow_tail,
            filters,
        );
        view.history_text = Rect::new(layout.x, history_y, width, view.history.height);
        let visible = content
            .iter()
            .skip(self.main_scroll)
            .take(usize::from(view.history.height));
        let links = visible_links(&mut self.link_paths, visible);
        self.paint_history_rows(view, content, &links);
        composer_banner_view(view, &banner, layout);
        self.recipient_bar_view(view, &recipients);
        self.composer_editor_view(view, local, layout);
        self.file_scroll = self.file_scroll.min(files.len().saturating_sub(1));
        file_rows(view, &files, self.file_scroll, layout);
        if view.file_path_at(self.detail_at.0, self.detail_at.1) != self.detail_path {
            self.detail_path = None;
        }
        self.file_detail_view(view, layout);
        self.recipient_menu_view(view, room, local);
        if let Some(focused) = self.delivery_menu {
            view.delivery_menu(local.delivery, focused);
        }
    }

    fn recipient_layout(&self, local: &LocalRoom, width: u16) -> RecipientLayout {
        super::super::recipients::layout(
            local.composer_recipients().filter_map(|id| {
                self.snapshot
                    .state
                    .agent(id)
                    .map(|agent| (agent.id, agent.name.as_str()))
            }),
            width.saturating_sub(delivery_pill_width(width)),
        )
    }

    fn paint_history_rows(&self, view: &mut View, content: &[Line], links: &[Vec<Candidate>]) {
        self.history_rows(view, content, links);
    }

    fn visible_history_anchor(&self) -> Option<super::super::history::RowAnchor> {
        (!self.history_follow_tail)
            .then(|| self.history.anchor_at(self.main_scroll))
            .flatten()
    }

    fn request_room_history(
        history: &mut super::super::history::History,
        thumbnails: &mut super::super::thumbnails::Thumbnails,
        snapshot: Arc<crate::messaging::coordinator::BusSnapshot>,
        room: RoomId,
        width: u16,
        now: u64,
        filters: crate::messaging::model::RoomHistoryFilters,
        submissions: std::collections::BTreeMap<
            crate::messaging::model::PromptId,
            super::super::LocalSendStatus,
        >,
    ) {
        history.request_lines_with_submissions(
            snapshot,
            room,
            width,
            now,
            thumbnails,
            filters,
            submissions,
        );
    }

    /// Dedicated inner banner line for Ctrl+T recall search or an active reply.
    fn composer_banner(&self, room: RoomId) -> String {
        if let Some(search) = self.history_search.as_ref() {
            let total = search.matches.len().max(1);
            return format!("search {}  {}/{total}", search.query, search.selected + 1);
        }
        self.locals
            .get(&room)
            .and_then(|local| local.reply)
            .map_or_else(String::new, |reply| {
                format!("Reply to message #{} (Esc to cancel)", reply.source.0)
            })
    }

    fn composer_layout(
        &self,
        view: &mut View,
        main: Rect,
        local: &LocalRoom,
        recipients: &RecipientLayout,
        banner_height: u16,
        has_files: bool,
    ) -> RoomLayout {
        let x = main.x + 2;
        let width = main.width.saturating_sub(4);
        // The composer box always ends on the last row; none is reserved.
        let composer_bottom = main.bottom();
        // Preserve the four-row room header, at least three history rows,
        // a three-row draft, and its chrome rows (four plus any inner banner).
        // The logical chip list still wraps without a row limit and scrolls
        // in this viewport.
        let base_chrome = 4 + banner_height;
        let bar_budget = composer_bottom.saturating_sub(10 + base_chrome);
        let mut bar_height = if recipients.chips.is_empty() {
            1
        } else {
            recipients.height.min((bar_budget / 3 * 3).max(3))
        };
        // Omit the empty attachment row only when reserving it would leave
        // the draft editor with zero visible rows on a very short terminal.
        let file_row = u16::from(has_files || composer_bottom > bar_height + base_chrome);
        let chrome_rows = 3 + file_row + banner_height;
        // Collapse the 3-row boxed recipient bar to a single inline row when
        // keeping it boxed (for example with an attachment and reply banner
        // at 8 rows) would otherwise leave zero editable draft rows.
        if bar_height > 1 && composer_bottom <= bar_height + chrome_rows {
            bar_height = 1;
        }
        view.recipient_max_scroll = if bar_height == 1 {
            0
        } else {
            recipients.height.saturating_sub(bar_height)
        };
        // One active draft per frame, independent of agent/pane cardinality.
        let max_height = composer_bottom.saturating_sub(bar_height + chrome_rows);
        let text_height = match local.composer_size {
            ComposerSize::Auto => wrap(&local.text.text, width)
                .len()
                .max(3)
                .min(usize::from(max_height)) as u16,
            ComposerSize::Full => max_height,
            ComposerSize::Compact => 3,
        }
        .min(max_height);
        let composer_y = composer_bottom.saturating_sub(text_height + bar_height + 2 + file_row);
        view.composer_box = Rect::new(
            main.x + 1,
            composer_y.saturating_sub(1 + banner_height),
            main.width.saturating_sub(2),
            text_height + bar_height + chrome_rows,
        )
        .intersection(main);
        view.composer_divider = Rect::new(
            main.x + 1,
            composer_y + bar_height,
            main.width.saturating_sub(2),
            1,
        )
        .intersection(main);
        let toolbar_margin = TOOLBAR_LEFT_MARGIN.min(width);
        view.recipient_bar = Rect::new(
            x + toolbar_margin,
            composer_y,
            width - toolbar_margin,
            bar_height,
        );
        RoomLayout {
            x,
            width,
            composer_y,
            bar_height,
            text_height,
            max_height,
        }
    }

    fn room_header(
        &self,
        view: &mut View,
        main: Rect,
        room: &Room,
        layout: RoomLayout,
        filters: crate::messaging::model::RoomHistoryFilters,
    ) -> u16 {
        let RoomLayout { x, width, .. } = layout;
        if view.composer_box.y > 1 {
            view.row(
                Rect::new(x, 1, width, 1),
                format!("# {}", room.name),
                None,
                false,
                false,
            );
        }
        if view.composer_box.y > 2 {
            let filter_x = x + width.saturating_sub(24);
            for (offset, label, enabled, action) in [
                (0, "* → You", filters.to_you, Action::ToggleToYou),
                (13, "You → *", filters.from_you, Action::ToggleFromYou),
            ] {
                let rect = Rect::new(
                    filter_x + offset,
                    2,
                    11.min(width.saturating_sub(offset)),
                    1,
                );
                view.row(
                    rect,
                    format!("[{}] {label}", if enabled { "x" } else { " " }),
                    Some(action),
                    false,
                    false,
                );
            }
        }
        // The expanded draft may hide the header. Every room gives the
        // remaining rows below its name, filters and divider to history or chat search.
        let mut history_y = 4;
        if history_y - 1 < view.composer_box.y {
            view.history_divider =
                Rect::new(main.x + 1, history_y - 1, main.width.saturating_sub(2), 1);
        }
        let notice = Rect::new(
            x,
            history_y,
            width,
            view.composer_box.y.saturating_sub(history_y),
        );
        history_y += self.agent_creation_error(view, room.id, notice);
        // The open search takes the top of the history pane, full width, and
        // the history shrinks by its height until it closes.
        if self.chat_search.is_some() && history_y + SEARCH_BOX_HEIGHT < view.composer_box.y {
            view.search_box = Rect::new(
                main.x + 1,
                history_y,
                main.width.saturating_sub(2),
                SEARCH_BOX_HEIGHT,
            );
            history_y += SEARCH_BOX_HEIGHT;
        }
        history_y
    }

    fn agent_creation_error(&self, view: &mut View, room: RoomId, rect: Rect) -> u16 {
        let mut used = 0;
        let available = rect.height.min(6);
        for (name, error) in self.agent_creation_errors(room) {
            if used >= available {
                break;
            }
            let reason = error.lines().next().unwrap_or(error);
            let text = format!("Could not add {name}: {reason}");
            let height = (wrap(&text, rect.width).len() as u16)
                .min(available - used)
                .min(3);
            view.lines(
                Rect::new(rect.x, rect.y + used, rect.width, height),
                &text,
                None,
                false,
            );
            used += height;
        }
        used
    }

    fn history_rows(&self, view: &mut View, content: &[Line], links: &[Vec<Candidate>]) {
        let Rect {
            x,
            y: history_y,
            width,
            ..
        } = view.history_text;
        let current_match = self
            .chat_search
            .as_ref()
            .and_then(|search| view.search_matches.get(search.current))
            .cloned();
        let selection =
            super::super::selection::normalize_history_selection(content, self.history_selection);
        for (index, line) in content
            .iter()
            .skip(self.main_scroll)
            .take(usize::from(view.history.height))
            .enumerate()
        {
            let rect = Rect::new(x, history_y + index as u16, width, 1);
            view.row(
                rect,
                &line.text,
                None,
                false,
                matches!(line.tone, Tone::Muted),
            );
            match &line.action {
                Some(Action::OpenFile(path)) => view.attachment_link(rect, line, path),
                Some(action @ Action::Reply(..)) => {
                    let label = "[Reply]";
                    let width = label.len() as u16;
                    if rect.width >= width {
                        let label_rect = Rect::new(rect.x, rect.y, width, 1);
                        view.row(label_rect, label, Some(action.clone()), false, false);
                        view.color_last_row(label_rect, ACCENT);
                    }
                }
                _ => {}
            }
            if let Some(thumbnail) = line.thumbnail.as_ref().filter(|thumbnail| {
                // Partly scrolled thumbnails keep their blank rows and name.
                thumbnail.row == 0
                    && thumbnail.cols <= width
                    && index + usize::from(thumbnail.rows) <= usize::from(view.history.height)
            }) {
                view.thumbnails.push(Placement {
                    path: Arc::clone(&thumbnail.path),
                    x,
                    y: rect.y,
                    cols: thumbnail.cols,
                    rows: thumbnail.rows,
                });
            }
            let line_index = self.main_scroll + index;
            if let Some((start, end)) =
                selection.filter(|(start, end)| (start.line..=end.line).contains(&line_index))
            {
                let from = if line_index == start.line {
                    start.offset
                } else {
                    0
                };
                let to = if line_index == end.line {
                    end.offset
                } else {
                    usize::MAX
                };
                let newline = content
                    .get(line_index + 1)
                    .is_some_and(|next| !next.continued);
                view.select(rect, &line.text, 0, &(from..to), newline);
            }
            self.history_row_styles(view, line, rect);
            view.text_links(rect, line, links.get(index).map_or(&[], Vec::as_slice));
            highlight_history_row(view, line, line_index, rect, current_match.as_ref());
        }
    }

    fn history_row_styles(&self, view: &mut View, line: &Line, rect: Rect) {
        let width = rect.width;
        let mut column = 0u16;
        for (text, tone) in &line.spans {
            let span_width = text.width() as u16;
            let color = match tone {
                Tone::You => Some(ACCENT),
                Tone::Bus => Some(GREY),
                Tone::Agent(id) => self.snapshot.state.agent(*id).map(|agent| {
                    message_name_color(&self.snapshot.state, self.room, agent, &self.settings)
                }),
                _ => None,
            };
            if let Some(color) = color {
                let span_rect = Rect::new(
                    rect.x + column,
                    rect.y,
                    span_width.min(width.saturating_sub(column)),
                    1,
                );
                view.row(span_rect, text, None, false, false);
                view.color_last_row(span_rect, color);
            }
            column = column.saturating_add(span_width);
        }
        let mut column = 0u16;
        for (text, style) in &line.styles {
            let span_width = text.width() as u16;
            let span_rect = Rect::new(
                rect.x + column,
                rect.y,
                span_width.min(width.saturating_sub(column)),
                1,
            );
            view.row(span_rect, text, None, false, false);
            view.style_last_row(span_rect, *style);
            column = column.saturating_add(span_width);
        }
    }

    fn composer_editor_view(&self, view: &mut View, local: &LocalRoom, layout: RoomLayout) {
        let RoomLayout {
            x,
            width,
            composer_y,
            bar_height,
            text_height,
            max_height,
        } = layout;
        let editor_y = composer_y + bar_height + 1;
        view.composer = Rect::new(x, editor_y, width, text_height);
        view.composer_max_height = max_height;
        (view.composer_scroll, view.composer_rows) = view.editor_scrolled(
            view.composer,
            &local.text,
            Some(Action::Composer),
            !self.recipient_menu
                && self.delivery_menu.is_none()
                && self.rename.is_none()
                && self.chat_search.is_none(),
            local.composer_scroll,
            self.view.composer_scroll,
        );
        if local.text.text.is_empty() {
            view.row(
                Rect::new(x, editor_y, width, 1),
                "Message selected agents…",
                Some(Action::Composer),
                false,
                true,
            );
        }
    }

    fn draft_files(&self, room: &Room) -> Vec<PathBuf> {
        self.current_draft_files(room.id)
    }

    fn file_detail_view(&self, view: &mut View, layout: RoomLayout) {
        let RoomLayout { x, width, .. } = layout;
        if let Some(path) = &self.detail_path {
            let lines = wrap(path, width);
            let above = view.composer_box.y.saturating_sub(4);
            let inside = view.composer.bottom().saturating_sub(view.recipient_bar.y);
            let (popup_bottom, max_height) = if lines.len() <= usize::from(above) || above >= inside
            {
                (view.composer_box.y, above)
            } else {
                (view.composer.bottom(), inside)
            };
            let height = lines.len().min(usize::from(max_height)) as u16;
            let popup = Rect::new(x, popup_bottom.saturating_sub(height), width, height);
            for (index, line) in lines.into_iter().take(usize::from(height)).enumerate() {
                view.overlay_row(
                    Rect::new(x, popup.y + index as u16, width, 1),
                    line,
                    None,
                    false,
                );
            }
            if view
                .cursor
                .as_ref()
                .is_some_and(|cursor| popup.contains((cursor.x, cursor.y).into()))
            {
                view.cursor = None;
            }
            view.selection.retain(|rect| !rect.intersects(popup));
            view.thumbnails
                .retain(|thumbnail| !thumbnail.rect().intersects(popup));
        }
    }
}

fn composer_banner_view(view: &mut View, banner: &str, layout: RoomLayout) {
    if banner.is_empty() {
        return;
    }
    let banner_y = view.composer_box.y.saturating_add(1);
    if banner_y >= view.recipient_bar.y || banner_y >= view.composer_box.bottom().saturating_sub(1)
    {
        return;
    }
    let margin = TOOLBAR_LEFT_MARGIN.min(layout.width);
    view.row(
        Rect::new(layout.x + margin, banner_y, layout.width - margin, 1),
        banner,
        None,
        false,
        false,
    );
}

fn history_search_view(
    history: &History,
    state: &BusState,
    search: &mut Option<ChatSearch>,
    anchor: Option<SearchAnchor>,
    view: &mut View,
    x: u16,
    width: u16,
    scroll: &mut usize,
    follow_tail: &mut bool,
    filters: RoomHistoryFilters,
) {
    view.history_max_scroll = history
        .cached()
        .len()
        .saturating_sub(usize::from(view.history.height));
    view.search_matches = search
        .as_ref()
        .map(|search| find_matches(history.cached(), search))
        .unwrap_or_default();
    if let Some(anchor) = anchor {
        if let Some(index) = anchor.restore(
            history,
            state,
            &view.search_matches,
            usize::from(view.history.height),
            scroll,
        ) {
            if let Some(search) = search.as_mut() {
                search.current = index;
            }
        }
    }
    update_chat_search(
        search,
        view,
        x,
        width,
        scroll,
        follow_tail,
        history.current_filters() == filters,
        history.has_older(),
    );
    *scroll = if *follow_tail {
        view.history_max_scroll
    } else {
        (*scroll).min(view.history_max_scroll)
    };
}

pub(in crate::client::rooms) fn update_chat_search(
    chat_search: &mut Option<ChatSearch>,
    view: &mut View,
    x: u16,
    width: u16,
    scroll: &mut usize,
    follow_tail: &mut bool,
    filters_current: bool,
    has_older: bool,
) {
    if let Some(search) = chat_search.as_mut() {
        let count = view.search_matches.len();
        if !filters_current {
            search_panel(view, search, x, width, count);
            return;
        }
        if search.jump_to_newest && (count > 0 || !has_older || search.query.is_empty()) {
            // A new query starts from the newest match, nearest the bottom.
            search.jump_to_newest = false;
            search.current = count.saturating_sub(1);
            if let Some((row, _)) = view.search_matches.last() {
                *follow_tail = false;
                *scroll = row.saturating_sub(usize::from(view.history.height) / 3);
            }
        }
        search.current = search.current.min(count.saturating_sub(1));
        search_panel(view, search, x, width, count);
    }
}

fn highlight_history_row(
    view: &mut View,
    line: &Line,
    line_index: usize,
    rect: Rect,
    current_match: Option<&(usize, std::ops::Range<usize>)>,
) {
    let width = rect.width;
    // Search matches are painted last, over any span colors.
    for (row, range) in view
        .search_matches
        .iter()
        .filter(|(row, _)| *row == line_index)
        .cloned()
        .collect::<Vec<_>>()
    {
        let Some(found) = line.text.get(range.clone()) else {
            continue;
        };
        let column = line.text[..range.start].width() as u16;
        let found_width = found.width() as u16;
        let span_rect = Rect::new(
            rect.x + column,
            rect.y,
            found_width.min(width.saturating_sub(column)),
            1,
        );
        let current = current_match == Some(&(row, range));
        view.row(span_rect, found, None, false, false);
        view.style_last_row(
            span_rect,
            Style::default().fg(Color::Rgb(24, 24, 28)).bg(if current {
                SEARCH_CURRENT
            } else {
                SEARCH_MATCH
            }),
        );
    }
}

fn file_rows(view: &mut View, files: &[PathBuf], scroll: usize, layout: RoomLayout) {
    let RoomLayout { x, width, .. } = layout;
    let file_y = layout.composer_y + layout.bar_height + 1 + layout.text_height;
    if !files.is_empty() {
        view.files = Rect::new(x, file_y, width, 1);
    }
    // Reserve overflow controls before placing chips, so even one very long
    // filename cannot consume the route to later files.
    let controls = files.len() > 1;
    let mut chip_x = x + if controls { 3 } else { 0 };
    let chip_right = x + width.saturating_sub(if controls { 3 } else { 0 });
    let mut shown = 0;
    for path in files.iter().skip(scroll) {
        let suffix = " ×]";
        let available = chip_right.saturating_sub(chip_x);
        if available < suffix.len() as u16 + 2 {
            break;
        }
        let name = display(&path.file_name().unwrap_or_default().to_string_lossy());
        let budget = available.saturating_sub(5);
        let mut used = 0;
        let clipped: String = name
            .chars()
            .take_while(|c| {
                used += c.width().unwrap_or(0) as u16;
                used <= budget
            })
            .collect();
        let label = format!("[{clipped}{suffix} ");
        let size = label.width() as u16;
        view.row(
            Rect::new(chip_x, file_y, size, 1),
            label,
            Some(Action::RemoveFile(path.clone())),
            false,
            true,
        );
        chip_x += size;
        shown += 1;
    }
    if controls && scroll > 0 {
        view.row(
            Rect::new(x, file_y, 2, 1),
            "<",
            Some(Action::ScrollFiles(false)),
            false,
            true,
        );
    }
    if controls && scroll + shown < files.len() {
        view.row(
            Rect::new(x + width.saturating_sub(2), file_y, 2, 1),
            ">",
            Some(Action::ScrollFiles(true)),
            false,
            true,
        );
    }
}
