//! Sidebar status, labels, animation colors and frame assembly.
use super::super::{
    agent_creation::{CreationState, DismissedAgentCreation},
    deletion::DeleteTarget,
};
use super::super::{
    forms::{Form, Rename, RenameTarget},
    BusUi,
};
use super::geometry::layout;
use super::text::cells;
use super::{cell_width, provider, status, wrap, Action, View, ACCENT};
use crate::messaging::model::{BusState, Room, RoomAgent, RoomId, RoomKind, RuntimeStatus};
use ratatui::{
    layout::Rect,
    style::{Color, Style},
};

const WORKING_MID: Color = Color::Rgb(68, 190, 84);
const WORKING_DIM: Color = Color::Rgb(36, 112, 52);
const BLOCKED_BRIGHT: Color = Color::Rgb(255, 92, 102);
const BLOCKED_MID: Color = Color::Rgb(205, 64, 72);
const BLOCKED_DIM: Color = Color::Rgb(128, 44, 52);

fn agent_status(state: &BusState, agent: &RoomAgent) -> &'static str {
    if state.orchestration_is_unavailable(agent)
        || !agent.hook_setup_confirmed
            && !agent.session_binding_invalidated
            && !agent.deletion_pending
    {
        "Unavailable"
    } else {
        status(agent.shown_status())
    }
}

/// The agent's identity color for the current color vision setting.
pub(super) fn identity_color(
    agent: &RoomAgent,
    settings: &crate::messaging::prefs::settings::BusSettings,
) -> Color {
    let [r, g, b] = if settings.color_blind_mode {
        agent.accessible_color
    } else {
        agent.color
    };
    Color::Rgb(r, g, b)
}

/// The color of an agent's name in a message: in a work room, every MASTER
/// orchestrator is drawn in You's green, which agent allocation (standard and
/// color blind) keeps clear of, so it never shares a worker's color. MASTER
/// itself keeps identity colors to tell its orchestrators apart.
pub(super) fn message_name_color(
    state: &BusState,
    open_room: Option<RoomId>,
    agent: &RoomAgent,
    settings: &crate::messaging::prefs::settings::BusSettings,
) -> Color {
    let in_master = |room| state.master_room().is_some_and(|master| master.id == room);
    if in_master(agent.room_id) && !open_room.is_some_and(in_master) {
        ACCENT
    } else {
        identity_color(agent, settings)
    }
}

fn midpoint_color(first: Color, second: Color) -> Color {
    let midpoint = |first: u8, second: u8| (u16::from(first) + u16::from(second)).div_ceil(2) as u8;
    match (first, second) {
        (Color::Rgb(fr, fg, fb), Color::Rgb(sr, sg, sb)) => {
            Color::Rgb(midpoint(fr, sr), midpoint(fg, sg), midpoint(fb, sb))
        }
        _ => first,
    }
}

fn working_status_colors(word: &str, keyframe: usize) -> Vec<Color> {
    let head = keyframe % word.len();
    word.chars()
        .enumerate()
        .map(|(index, _)| {
            if index == head {
                ACCENT
            } else if index.abs_diff(head) == 1 {
                WORKING_MID
            } else {
                WORKING_DIM
            }
        })
        .collect()
}

/// Animated colors for a status word shown on an agent or room row.
fn animated_status_colors(word: &str, phase: u8) -> Option<Vec<Color>> {
    match word {
        "Working" => {
            let keyframe = usize::from(phase / 2);
            let current = working_status_colors(word, keyframe);
            if phase.is_multiple_of(2) {
                Some(current)
            } else {
                let next = working_status_colors(word, keyframe + 1);
                Some(
                    current
                        .into_iter()
                        .zip(next)
                        .map(|(current, next)| midpoint_color(current, next))
                        .collect(),
                )
            }
        }
        "Blocked" => {
            let keyframe = phase / 2;
            let color_at = |keyframe| match keyframe % 6 {
                0 | 5 => BLOCKED_DIM,
                2 | 3 => BLOCKED_BRIGHT,
                _ => BLOCKED_MID,
            };
            let current = color_at(keyframe);
            let color = if phase.is_multiple_of(2) {
                current
            } else {
                midpoint_color(current, color_at(keyframe + 1))
            };
            Some(vec![color; word.len()])
        }
        _ => None,
    }
}

/// Rows taken by the MASTER room entry and the gap before ROOMS.
const MASTER_SECTION_ROWS: usize = 2;

/// Name and count, then one blank row before the next work room.
const WORK_ROOM_STRIDE: usize = 3;

/// Rows of a MASTER agent: name, provider, orchestrated room and a gap.
const MASTER_AGENT_ROWS: usize = 4;

/// The logical row of the ROOMS header, below the permanent MASTER entry.
fn sidebar_rooms_header(state: &BusState, _selected: Option<RoomId>) -> usize {
    if state.master_room().is_some() {
        1 + MASTER_SECTION_ROWS
    } else {
        1
    }
}

/// ACTIVE follows the displayed agent status; Unavailable agents remain in TOTAL.
fn sidebar_agent_counts(state: &BusState, room: RoomId) -> (usize, usize) {
    state
        .agents()
        .filter(|agent| agent.room_id == room)
        .fold((0, 0), |(active, total), agent| {
            (
                active + usize::from(matches!(agent_status(state, agent), "Working" | "Blocked")),
                total + 1,
            )
        })
}

/// The logical sidebar row of a room: MASTER is the first entry, alone above
/// the rest; work rooms follow the ROOMS header regardless of selection.
pub(in crate::client::rooms) fn sidebar_room_row(
    state: &BusState,
    room: RoomId,
    selected: Option<RoomId>,
) -> Option<usize> {
    if state.master_room().is_some_and(|master| master.id == room) {
        return Some(1);
    }
    let first = sidebar_rooms_header(state, selected) + 2;
    state
        .rooms()
        .filter(|candidate| candidate.kind == RoomKind::Work)
        .position(|candidate| candidate.id == room)
        .map(|index| first + index * WORK_ROOM_STRIDE)
}

/// A room's sidebar label, its name truncated to fit in `width` cells.
pub(in crate::client::rooms) fn room_label(room: &Room, width: usize) -> String {
    if width <= 2 {
        return "# ".chars().take(width).collect();
    }
    let room_width = width.saturating_sub(2);
    let name = if cells(&room.name) <= room_width {
        room.name.clone()
    } else {
        let mut name = String::new();
        let mut used = 0;
        for c in room.name.chars() {
            if used + cell_width(c) + 1 > room_width {
                break;
            }
            used += cell_width(c);
            name.push(c);
        }
        name.push('…');
        name
    };
    format!("# {name}")
}

/// Reserve the suffix before truncating, so the unseen marker always fits.
fn sidebar_room_label(room: &Room, width: u16) -> String {
    if room.unseen_to_developer {
        match width {
            0 => String::new(),
            1 | 2 => "●".into(),
            _ => format!("{} ●", room_label(room, usize::from(width - 2))),
        }
    } else {
        room_label(room, usize::from(width))
    }
}

/// The MASTER line under an agent's provider names the room it orchestrates.
/// An unavailable target stays blank; its cause is client-log-only.
pub(in crate::client::rooms) fn orchestrated_room_label(
    state: &BusState,
    agent: &RoomAgent,
) -> String {
    agent
        .orchestrates
        .and_then(|room| state.room(room))
        .map_or_else(String::new, |room| format!("# {}", room.name))
}

/// Measured agent rows, shared by height calculation and visible-row drawing.
struct SidebarAgent<'a> {
    agent: &'a RoomAgent,
    in_master: bool,
    rename_error: Vec<String>,
    paths: Vec<String>,
    height: usize,
}

#[derive(Clone, Copy)]
struct SidebarViewport {
    sidebar: Rect,
    offset: usize,
    visible_end: usize,
}
impl SidebarViewport {
    fn at(self, x: u16, y: usize, width: u16) -> Rect {
        if (self.offset..self.visible_end).contains(&y) {
            Rect::new(x, (y - self.offset) as u16, width, 1)
        } else {
            Rect::default()
        }
    }
}

struct AgentHeadingRects {
    name: Rect,
    status: Rect,
    delete: Rect,
}

fn sidebar_agent_heading_rects(
    viewport: SidebarViewport,
    y: usize,
    status_len: u16,
) -> AgentHeadingRects {
    let sw = viewport.sidebar.width.saturating_sub(3);
    let status_end = viewport.sidebar.width.saturating_sub(4);
    let name_width = sw.saturating_sub(status_len + 3);
    let status_start = status_end.saturating_sub(status_len).max(1);
    let status_width = status_end.saturating_sub(status_start);
    let delete_width = u16::from(sw > 0);
    AgentHeadingRects {
        name: viewport.at(1, y, name_width),
        status: viewport.at(status_start, y, status_width),
        delete: viewport.at(viewport.sidebar.width.saturating_sub(3), y, delete_width),
    }
}

/// Black on bright red, so a permission-bypass run is never missed.
const YOLO_BADGE: &str = "YOLO";
const YOLO_BADGE_RED: Color = Color::Rgb(255, 0, 0);

impl BusUi {
    pub fn cursor(&self) -> Option<crate::protocol::wire::CursorState> {
        self.view.cursor.clone()
    }

    pub fn compute_view(&mut self, cols: u16, rows: u16) {
        static COMPUTE_VIEW: crate::utils::perf::Timer =
            crate::utils::perf::Timer::new("client.compute_view");
        let _timer = COMPUTE_VIEW.start();
        self.sync_agent_notices();
        let key = super::super::ViewKey {
            room: self.room,
            terminal: self.terminal,
            form: self.form.as_ref().map(std::mem::discriminant),
            deletion: self.deletion.is_some(),
        };
        if self
            .view_key
            .replace(key)
            .is_some_and(|previous| previous != key)
        {
            self.full_repaint = true;
        }
        let layout = layout(cols, rows, self.settings.sidebar_width);
        let sidebar = layout.sidebar;
        let main = layout.pane_surface;
        let mut view = View {
            sidebar,
            ..View::default()
        };
        self.sidebar_view(&mut view, rows);
        if let Some(form) = &self.form {
            self.form_view(&mut view, main, form);
        } else if self.terminal.is_none() {
            self.room_view(&mut view, main);
        } else {
            view.lines(
                Rect::new(main.x + 2, 2, main.width.saturating_sub(4), 3),
                "Opening agent… Room remains available in the sidebar.",
                None,
                true,
            );
        }
        if self.deletion.is_some() {
            self.delete_view(&mut view, Rect::new(0, 0, cols, rows));
        }
        // Kitty images draw above text, so hide them under forms, dialogs,
        // agent terminals, and the inline rename field.
        if view.dialog.width > 0
            || self.form.is_some()
            || self.deletion.is_some()
            || self.terminal.is_some()
            || self.rename.is_some()
        {
            view.thumbnails.clear();
        }
        self.view = view;
        #[cfg(feature = "dev-tools")]
        self.publish_hits(cols, rows);
    }
    fn sidebar_view(&mut self, view: &mut View, rows: u16) {
        let sidebar = view.sidebar;
        let sw = sidebar.width.saturating_sub(3);
        let rooms: Vec<_> = self.snapshot.state.rooms().collect();
        let agents = Self::sidebar_measure_agents(
            &self.snapshot.state,
            self.room,
            self.rename.as_ref(),
            &self.dismissed_agent_creations,
            sw,
        );
        let work_rooms = rooms
            .iter()
            .filter(|room| room.kind == RoomKind::Work)
            .count();
        // The last work room has no trailing spacer before the divider.
        let work_room_rows = (work_rooms * WORK_ROOM_STRIDE).saturating_sub(1);
        let master_rows =
            usize::from(self.snapshot.state.master_room().is_some()) * MASTER_SECTION_ROWS;
        // Leading gap, ROOMS header, gap, divider, `# room` agents header,
        // gap: six fixed rows around the room and agent entries.
        let content_height = 6
            + master_rows
            + work_room_rows
            + agents.iter().map(|entry| entry.height).sum::<usize>()
            + self.provisional_agents().count() * 2;
        let notices = u16::from(self.quitting.is_some());
        // The footer stays pinned below any exit notices.
        let footer_rows = 2 + u16::from(cfg!(feature = "dev-tools"));
        view.sidebar_body = Rect::new(
            0,
            0,
            sidebar.width,
            rows.saturating_sub(notices + footer_rows),
        );
        view.sidebar_max_scroll =
            content_height.saturating_sub(usize::from(view.sidebar_body.height));
        self.sidebar_scroll = self.sidebar_scroll.min(view.sidebar_max_scroll);
        let offset = self.sidebar_scroll;
        let visible_end = offset + usize::from(view.sidebar_body.height);
        let viewport = SidebarViewport {
            sidebar,
            offset,
            visible_end,
        };
        let rooms_header = sidebar_rooms_header(&self.snapshot.state, self.room);
        let divider_row = rooms_header + 2 + work_room_rows;
        let agents_header = divider_row + 1;
        self.sidebar_room_rows(view, viewport, &rooms, rooms_header);
        view.sidebar_divider = viewport.at(1, divider_row, sw);
        self.sidebar_agent_rows(view, viewport, agents, agents_header);
        self.sidebar_footer(view, rows);
    }

    fn sidebar_measure_agents<'a>(
        state: &'a BusState,
        room: Option<RoomId>,
        rename: Option<&Rename>,
        dismissed: &std::collections::BTreeMap<u64, DismissedAgentCreation>,
        sw: u16,
    ) -> Vec<SidebarAgent<'a>> {
        // Measure logical sidebar rows once; only visible rows become labels
        // and hit targets. Expanded paths supply both height and display lines.
        state
            .agents()
            .filter(|a| {
                Some(a.room_id) == room
                    && !dismissed.values().any(|entry| entry.agent == Some(a.id))
            })
            .map(|agent| {
                let rename_error = rename
                    .filter(|r| r.target == RenameTarget::Agent(agent.id))
                    .and_then(|r| r.error.as_deref())
                    .map_or_else(Vec::new, |error| wrap(error, sw));
                let in_master = state
                    .master_room()
                    .is_some_and(|master| master.id == agent.room_id);
                if in_master {
                    return SidebarAgent {
                        agent,
                        in_master,
                        height: MASTER_AGENT_ROWS + rename_error.len(),
                        rename_error,
                        paths: Vec::new(),
                    };
                }
                let paths = if agent.details_disclosed {
                    wrap(&agent.cwd.to_string_lossy(), sw)
                } else {
                    Vec::new()
                };
                let height = 3
                    + rename_error.len()
                    + usize::from(agent.details_disclosed && agent.branch.is_some())
                    + paths.len();
                SidebarAgent {
                    agent,
                    in_master: false,
                    rename_error,
                    paths,
                    height,
                }
            })
            .collect()
    }

    fn sidebar_room_rows(
        &self,
        view: &mut View,
        viewport: SidebarViewport,
        rooms: &[&Room],
        rooms_header: usize,
    ) {
        let sw = viewport.sidebar.width.saturating_sub(3);
        let status_end = viewport.sidebar.width.saturating_sub(4);
        view.row(viewport.at(1, rooms_header, sw), "ROOMS", None, false, true);
        view.row(
            viewport.at(viewport.sidebar.width.saturating_sub(3), rooms_header, 1),
            "+",
            Some(Action::NewRoom),
            false,
            false,
        );
        for room in rooms {
            let Some(row) = sidebar_room_row(&self.snapshot.state, room.id, self.room) else {
                continue;
            };
            // A work room's status sits left of its delete button, as on agent
            // rows; MASTER shows just its name.
            let right = match room.kind {
                RoomKind::Work => status(self.snapshot.state.room_status(room.id)),
                RoomKind::Master => "",
            };
            let name_width = if right.is_empty() {
                sw.saturating_sub(2)
            } else {
                sw.saturating_sub(right.len() as u16 + 3)
            };
            let name_width = name_width.max(u16::from(room.unseen_to_developer)).min(sw);
            let rect = viewport.at(1, row, name_width);
            if rect.height > 0 {
                let label = sidebar_room_label(room, name_width);
                if let Some(rename) = self
                    .rename
                    .as_ref()
                    .filter(|r| r.target == RenameTarget::Room(room.id))
                {
                    view.editor(rect, &rename.editor, Some(Action::Room(room.id)), true);
                } else {
                    view.row(
                        rect,
                        &label,
                        Some(Action::Room(room.id)),
                        Some(room.id) == self.room && self.terminal.is_none(),
                        false,
                    );
                    if room.unseen_to_developer && !label.is_empty() {
                        let dot = Rect::new(rect.x + cells(&label) as u16 - 1, rect.y, 1, 1);
                        view.row(dot, "●", Some(Action::Room(room.id)), false, false);
                        view.color_last_row(dot, ACCENT);
                    }
                }
                if !right.is_empty() {
                    let status_start = status_end.saturating_sub(right.len() as u16).max(
                        if room.unseen_to_developer {
                            1 + name_width
                        } else {
                            0
                        },
                    );
                    let status_rect =
                        viewport.at(status_start, row, status_end.saturating_sub(status_start));
                    view.row(status_rect, right, Some(Action::Room(room.id)), false, true);
                    if let Some(colors) = animated_status_colors(right, self.status_animation_phase)
                    {
                        view.color_last_row_characters(status_rect, colors);
                    }
                }
                // MASTER is permanent, so it never offers a delete button.
                if Some(room.id) == self.room && room.kind == RoomKind::Work {
                    view.row(
                        viewport.at(viewport.sidebar.width.saturating_sub(3), row, 1),
                        "×",
                        Some(Action::Delete(DeleteTarget::Room(room.id))),
                        false,
                        true,
                    );
                }
            }
            if room.kind == RoomKind::Master {
                continue;
            }
            let (active, total) = sidebar_agent_counts(&self.snapshot.state, room.id);
            let count = format!("{active}/{total}");
            let count_width = count.len() as u16;
            view.row(
                viewport.at(1, row + 1, sw.saturating_sub(count_width + 1)),
                "Agents",
                Some(Action::Room(room.id)),
                false,
                true,
            );
            view.row(
                viewport.at(1 + sw.saturating_sub(count_width), row + 1, count_width),
                count,
                Some(Action::Room(room.id)),
                false,
                true,
            );
        }
    }

    fn sidebar_agent_rows(
        &self,
        view: &mut View,
        viewport: SidebarViewport,
        agents: Vec<SidebarAgent<'_>>,
        agents_header: usize,
    ) {
        let sw = viewport.sidebar.width.saturating_sub(3);
        let mut y = agents_header;
        // The header names the open room, `# name`, so the list below reads
        // as that room's agents; a generic AGENTS heading said less. The
        // name stops two cells short of the `+` so the two never collide.
        if let Some(room) = self.room.and_then(|room| self.snapshot.state.room(room)) {
            let header = room_label(room, usize::from(sw.saturating_sub(2)));
            view.row(
                viewport.at(1, y, sw.saturating_sub(2)),
                &header,
                None,
                false,
                false,
            );
        }
        view.row(
            viewport.at(viewport.sidebar.width.saturating_sub(3), y, 1),
            "+",
            Some(Action::NewAgent),
            false,
            false,
        );
        y = self.sidebar_provisional_agents(view, viewport, y + 2);
        for SidebarAgent {
            agent,
            in_master,
            rename_error,
            paths,
            height,
        } in agents
        {
            if y >= viewport.visible_end {
                break;
            }
            if y + height <= viewport.offset {
                y += height;
                continue;
            }
            self.sidebar_agent_heading(view, viewport, agent, y);
            y += 1;
            for line in rename_error {
                view.row(viewport.at(1, y, sw), line, None, false, false);
                y += 1;
            }
            view.row(
                viewport.at(1, y, sw.saturating_sub(2)),
                provider(agent.provider),
                Some(Action::Agent(agent.id)),
                false,
                true,
            );
            if in_master {
                y += 1;
                // An orchestrator keeps its room for life, so the room line
                // opens that room instead of offering to reassign it.
                view.row(
                    viewport.at(1, y, sw),
                    orchestrated_room_label(&self.snapshot.state, agent),
                    agent
                        .orchestrates
                        .filter(|room| self.snapshot.state.room(*room).is_some())
                        .map(Action::Room),
                    false,
                    true,
                );
                y += 2;
                continue;
            }
            view.row(
                viewport.at(viewport.sidebar.width.saturating_sub(3), y, 1),
                if agent.details_disclosed { "v" } else { ">" },
                Some(Action::Details(agent.id)),
                false,
                true,
            );
            y += 1;
            if agent.details_disclosed {
                if let Some(branch) = &agent.branch {
                    view.row(viewport.at(1, y, sw), branch, None, false, true);
                    y += 1;
                }
                for line in paths {
                    view.row(viewport.at(1, y, sw), line, None, false, true);
                    y += 1;
                }
            }
            y += 1;
        }
    }

    fn sidebar_provisional_agents(
        &self,
        view: &mut View,
        viewport: SidebarViewport,
        mut y: usize,
    ) -> usize {
        for (id, creation) in self.provisional_agents() {
            let (status, action) = match &creation.state {
                CreationState::Launching => ("Launching", None),
                CreationState::NeedsConsent(_) => {
                    ("Review hooks", Some(Action::ReviewAgentSetup(*id)))
                }
                CreationState::Failed(_) => ("Unavailable", None),
            };
            let rects = sidebar_agent_heading_rects(viewport, y, status.len() as u16);
            view.row(rects.name, &creation.name, action.clone(), false, false);
            view.row(rects.status, status, action, false, true);
            view.row(
                rects.delete,
                "×",
                Some(Action::DismissProvisionalAgent(*id)),
                false,
                true,
            );
            y += 2;
        }
        y
    }

    fn sidebar_agent_heading(
        &self,
        view: &mut View,
        viewport: SidebarViewport,
        agent: &RoomAgent,
        y: usize,
    ) {
        let right = agent_status(&self.snapshot.state, agent);
        let rects = sidebar_agent_heading_rects(viewport, y, right.len() as u16);
        if let Some(rename) = self
            .rename
            .as_ref()
            .filter(|r| r.target == RenameTarget::Agent(agent.id))
        {
            view.editor(
                rects.name,
                &rename.editor,
                Some(Action::Agent(agent.id)),
                true,
            );
        } else {
            view.row(
                rects.name,
                &agent.name,
                Some(Action::Agent(agent.id)),
                self.terminal == Some(agent.id),
                false,
            );
            view.color_last_row(rects.name, identity_color(agent, &self.settings));
        }
        view.row(
            rects.status,
            right,
            Some(Action::Agent(agent.id)),
            false,
            true,
        );
        if let Some(colors) = animated_status_colors(right, self.status_animation_phase) {
            view.color_last_row_characters(rects.status, colors);
        }
        view.row(
            rects.delete,
            "×",
            Some(Action::Delete(DeleteTarget::Agent(agent.id))),
            false,
            true,
        );
    }

    fn sidebar_footer(&self, view: &mut View, rows: u16) {
        let sw = view.sidebar.width.saturating_sub(3);
        let build_row = u16::from(cfg!(feature = "dev-tools"));
        view.row(
            Rect::new(1, rows.saturating_sub(3 + build_row), sw, 1),
            if self.quitting.is_some() {
                "Saving before exit…"
            } else {
                ""
            },
            None,
            false,
            true,
        );
        view.settings_divider = Rect::new(1, rows.saturating_sub(2 + build_row), sw, 1);
        #[cfg(feature = "dev-tools")]
        view.row(
            Rect::new(1, rows.saturating_sub(2), sw, 1),
            self.server_build_sha
                .as_deref()
                .and_then(|sha| sha.get(..8))
                .unwrap_or("unknown"),
            None,
            false,
            true,
        );
        let settings_width = ("Settings".len() as u16).min(sw);
        view.row(
            Rect::new(1, rows.saturating_sub(1), settings_width, 1),
            "Settings",
            Some(Action::Settings),
            matches!(
                self.form,
                Some(Form::Settings | Form::ErrorOrchestrator { .. })
            ),
            false,
        );
        // A plain label at the row's right edge, wherever the sidebar ends;
        // it never covers the Settings button, so a narrow sidebar drops it.
        if self.yolo && sw > settings_width + YOLO_BADGE.len() as u16 {
            let badge = Rect::new(
                1 + sw - YOLO_BADGE.len() as u16,
                rows.saturating_sub(1),
                YOLO_BADGE.len() as u16,
                1,
            );
            view.row(badge, YOLO_BADGE, None, false, false);
            view.style_last_row(badge, Style::default().fg(Color::Black).bg(YOLO_BADGE_RED));
        }
    }
}
pub(super) fn status_name(value: RuntimeStatus) -> &'static str {
    status(value)
}
