//! Conservative observation of Antigravity CLI (`agy`) framed composer.
use super::{composer::collapsed_paste, matches_rows, styled_chars};
use crate::agents::AgentKind;
use crate::terminal::runtime::InputObservation;

pub(super) fn observe(
    screen: &str,
    expected: &str,
    cursor: Option<(u16, u16)>,
) -> InputObservation {
    let styled: Vec<_> = screen.lines().map(styled_chars).collect();
    let plain_lines: Vec<String> = styled
        .iter()
        .map(|chars| chars.iter().map(|c| c.character).collect())
        .collect();
    let plain = plain_lines.join("\n");
    let detection = crate::agents::manifest::detect_with_osc(
        AgentKind::Antigravity,
        crate::agents::manifest::DetectionInput {
            screen: &plain,
            osc_title: "",
            osc_progress: "",
        },
    );
    if detection.visible_blocker || crate::terminal::driver::has_input_controls(&plain) {
        return InputObservation::Unavailable;
    }
    let Some(rows) = rows_from_styled(&styled, &plain_lines, cursor) else {
        return if detection.visible_working {
            InputObservation::Accepted
        } else {
            InputObservation::Unavailable
        };
    };
    if rows.len() == 1 && rows[0].is_empty() {
        return InputObservation::Empty;
    }
    let body = rows.join("\n");
    let trimmed = body.trim();
    let expected = expected.replace("\r\n", "\n").replace('\r', "\n");
    if collapsed_paste(AgentKind::Antigravity, trimmed, &expected) {
        return InputObservation::Pending;
    }
    if trimmed.contains("[Pasted text #") || trimmed.contains("[Image #") {
        return InputObservation::Unavailable;
    }
    if matches_rows(&rows, &expected) || normalize(trimmed) == normalize(&expected) {
        InputObservation::Pending
    } else {
        InputObservation::Other
    }
}

pub(super) fn input(screen: &str, cursor: Option<(u16, u16)>) -> Option<String> {
    let styled: Vec<_> = screen.lines().map(styled_chars).collect();
    let plain_lines: Vec<String> = styled
        .iter()
        .map(|chars| chars.iter().map(|c| c.character).collect())
        .collect();
    let plain = plain_lines.join("\n");
    let detection = crate::agents::manifest::detect_with_osc(
        AgentKind::Antigravity,
        crate::agents::manifest::DetectionInput {
            screen: &plain,
            osc_title: "",
            osc_progress: "",
        },
    );
    if detection.visible_blocker || crate::terminal::driver::has_input_controls(&plain) {
        return None;
    }
    Some(rows_from_styled(&styled, &plain_lines, cursor)?.join("\n"))
}

fn normalize(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

fn is_rule(line: &str) -> bool {
    let trimmed = line.trim();
    let count = trimmed.chars().count();
    count >= 10 && trimmed.chars().all(|c| c == '─')
}

fn preceding_rule(lines: &[String], end: usize) -> Option<usize> {
    lines[..end].iter().rposition(|line| is_rule(line))
}

fn is_task_row(row: &str) -> bool {
    let Some((timestamp, task)) = row.strip_prefix("● [").and_then(|row| row.split_once("] "))
    else {
        return false;
    };
    !task.is_empty()
        && timestamp.len() == 8
        && timestamp
            .bytes()
            .enumerate()
            .all(|(index, byte)| match index {
                2 | 5 => byte == b':',
                _ => byte.is_ascii_digit(),
            })
}

fn is_subagent_row(row: &str) -> bool {
    row.strip_prefix("● Agent(")
        .and_then(|rest| rest.split_once(')'))
        .is_some_and(|(name, _)| !name.trim().is_empty())
}

fn is_tray_overflow_row(row: &str) -> bool {
    let Some(rest) = row.strip_prefix("↓ ").or_else(|| row.strip_prefix("↑ ")) else {
        return false;
    };
    let Some(count) = rest.strip_suffix(" more") else {
        return false;
    };
    count.parse::<usize>().ok().is_some_and(|n| n > 0)
}

fn is_positive_count_label(segment: &str, suffix: &str) -> bool {
    segment
        .strip_suffix(suffix)
        .and_then(|count| count.parse::<usize>().ok())
        .is_some_and(|count| count > 0)
}

fn footer_has_task_tray(footer: &str) -> bool {
    let mut has_count = false;
    let mut has_tasks_cmd = false;
    for segment in footer.split(" · ") {
        let segment = segment.trim();
        has_count |= is_positive_count_label(segment, " task(s)");
        has_tasks_cmd |= segment == "/tasks";
    }
    has_count && has_tasks_cmd
}

fn footer_has_subagent_tray(footer: &str) -> bool {
    footer
        .split(" · ")
        .any(|segment| is_positive_count_label(segment.trim(), " subagent(s)"))
}

fn is_agy_status_segment(segment: &str) -> bool {
    matches!(
        segment,
        "minimal" | "low" | "medium" | "high" | "max" | "/tasks"
    ) || is_positive_count_label(segment, " task(s)")
        || is_positive_count_label(segment, " subagent(s)")
}

fn is_mode_placeholder(text: &str) -> bool {
    [
        "Auto mode: edits & safe commands auto-approved",
        "Accept-edits mode: file edits auto-approved",
        "--dangerously-skip-permissions: auto-approving all tool permissions",
        "Plan mode:",
    ]
    .iter()
    .any(|prefix| {
        text.starts_with(prefix)
            || (prefix.starts_with(text.trim_end_matches("..."))
                && text.ends_with("...")
                && text.len() >= 16)
    })
}

fn is_agy_footer(footer: &str) -> bool {
    if footer.starts_with("? for shortcuts") || footer.starts_with("esc to cancel") {
        return true;
    }
    // Between model calls, AGY can render only its right-aligned status.
    let Some((mode, details)) = footer.split_once(" · ") else {
        return false;
    };
    matches!(mode, "auto" | "plan" | "accept-edits" | "yolo")
        && details.split_once(" · ").is_some_and(|(model, status)| {
            !model.is_empty()
                && status
                    .split(" · ")
                    .all(|seg| is_agy_status_segment(seg.trim()))
        })
}

fn rows_from_styled(
    styled: &[Vec<super::StyledChar>],
    plain_lines: &[String],
    cursor: Option<(u16, u16)>,
) -> Option<Vec<String>> {
    let last_rule = preceding_rule(plain_lines, plain_lines.len())?;
    let footer = plain_lines[last_rule + 1..]
        .iter()
        .find(|line| !line.trim().is_empty())
        .map(|line| line.trim().to_ascii_lowercase())?;
    if !is_agy_footer(&footer) {
        return None;
    }
    // The background task / subagent tray sits between the composer and status
    // bar. Step over it only when both the footer and the enclosed rows identify it.
    let previous = preceding_rule(plain_lines, last_rule)?;
    let tray = &plain_lines[previous + 1..last_rule];
    let has_tasks = footer_has_task_tray(&footer);
    let has_subagents = footer_has_subagent_tray(&footer);
    let tray_rows: Vec<&str> = tray
        .iter()
        .map(|row| row.trim())
        .filter(|row| !row.is_empty())
        .collect();
    let tray_matches_footer = (has_tasks || has_subagents)
        && tray_rows
            .iter()
            .any(|row| (has_tasks && is_task_row(row)) || (has_subagents && is_subagent_row(row)))
        && tray_rows.iter().all(|row| {
            (has_tasks && is_task_row(row))
                || (has_subagents && is_subagent_row(row))
                || is_tray_overflow_row(row)
        });
    let bottom = if tray_matches_footer {
        previous
    } else {
        last_rule
    };
    let top = preceding_rule(plain_lines, bottom)?;
    if bottom <= top + 1 || bottom - top > 64 {
        return None;
    }
    let interior = &plain_lines[top + 1..bottom];
    let prompt_rel = interior.iter().position(|line| !line.trim().is_empty())?;
    let prompt_idx = top + 1 + prompt_rel;

    // Strip SGR faint placeholder cells unless a paste chip is present.
    let render_line = |idx: usize| -> String {
        let plain = &plain_lines[idx];
        if plain.contains("[Pasted text #") {
            plain.clone()
        } else {
            styled[idx]
                .iter()
                .filter_map(|c| (!c.faint).then_some(c.character))
                .collect()
        }
    };

    let prompt_rendered = render_line(prompt_idx);
    let prompt_trimmed = prompt_rendered.trim_start();
    let mut first = prompt_trimmed
        .strip_prefix("> ")
        .or_else(|| prompt_trimmed.strip_prefix('>'))?
        .trim_end()
        .to_owned();

    let mut rows = vec![first.clone()];
    for idx in prompt_idx + 1..bottom {
        let cont = render_line(idx);
        let stripped = cont.strip_prefix("  ").unwrap_or(cont.as_str()).trim_end();
        rows.push(stripped.to_owned());
    }
    while rows.len() > 1 && rows.last().is_some_and(String::is_empty) {
        rows.pop();
    }

    // Non-faint execution-mode placeholder text is cleared only when the cursor
    // is confirmed parked at the start of the prompt row (`col <= 2`); a real
    // user draft starting with e.g. `Plan mode:` moves the cursor past column 2.
    if rows.len() == 1 {
        let cursor_at_prompt_start =
            cursor.is_some_and(|(col, row)| col <= 2 && usize::from(row) == prompt_idx);
        let plain_prompt_body = plain_lines[prompt_idx]
            .trim_start()
            .trim_start_matches('>')
            .trim_start();
        if cursor_at_prompt_start
            && (is_mode_placeholder(&first) || is_mode_placeholder(plain_prompt_body))
        {
            first.clear();
            rows[0] = first;
        }
    }
    Some(rows)
}
