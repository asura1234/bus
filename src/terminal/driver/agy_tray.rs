//! AGY background task / subagent tray and status-bar boundary helpers used by
//! the input-control blocker scanner.
use std::ops::Range;

use super::blocker::plain;

fn agy_task_row(row: &str) -> bool {
    row.strip_prefix("● [")
        .and_then(|rest| rest.split_once("] "))
        .is_some_and(|(time, _)| {
            time.len() == 8
                && time.bytes().enumerate().all(|(column, byte)| {
                    if matches!(column, 2 | 5) {
                        byte == b':'
                    } else {
                        byte.is_ascii_digit()
                    }
                })
        })
}

fn agy_subagent_row(row: &str) -> bool {
    row.strip_prefix("● Agent(")
        .and_then(|rest| rest.split_once(')'))
        .is_some_and(|(name, _)| !name.trim().is_empty())
}

fn agy_tray_overflow_row(row: &str) -> bool {
    row.strip_prefix("↓ ")
        .or_else(|| row.strip_prefix("↑ "))
        .and_then(|rest| rest.strip_suffix(" more"))
        .and_then(|count| count.parse::<usize>().ok())
        .is_some_and(|count| count > 0)
}

fn agy_tray_entry_row(row: &str) -> bool {
    agy_task_row(row) || agy_subagent_row(row)
}

fn agy_tray_row(row: &str) -> bool {
    agy_tray_entry_row(row) || agy_tray_overflow_row(row)
}

pub(super) fn is_agy_status_footer(row: &str) -> bool {
    let lower = row.to_ascii_lowercase();
    if lower.starts_with("? for shortcuts") || lower.starts_with("esc to cancel") {
        return true;
    }
    let Some((mode, details)) = lower.split_once(" · ") else {
        return false;
    };
    matches!(mode, "auto" | "plan" | "accept-edits" | "yolo")
        && details.split_once(" · ").is_some_and(|(model, status)| {
            !model.is_empty()
                && status.split(" · ").all(|segment| {
                    let segment = segment.trim();
                    matches!(
                        segment,
                        "minimal" | "low" | "medium" | "high" | "max" | "/tasks"
                    ) || segment
                        .strip_suffix(" task(s)")
                        .or_else(|| segment.strip_suffix(" subagent(s)"))
                        .and_then(|count| count.parse::<usize>().ok())
                        .is_some_and(|count| count > 0)
                })
        })
}

pub(super) fn agy_tray_and_footer(
    rows: &[String],
    composer_start: usize,
    after_composer: usize,
) -> Option<(Option<Range<usize>>, usize)> {
    let mut below = rows
        .iter()
        .enumerate()
        .skip(after_composer)
        .map(|(index, row)| (index, plain(row)))
        .filter(|(_, row)| !row.is_empty());
    let (index, row) = below.next()?;
    if !plain(&rows[composer_start]).starts_with('>') || !agy_tray_row(row) {
        return Some((None, index));
    }
    let mut has_entry = agy_tray_entry_row(row);
    // The background task / subagent tray has its own closing rule above the status bar.
    let (rule_idx, rule) = below.find(|(_, row)| {
        if agy_tray_entry_row(row) {
            has_entry = true;
            false
        } else {
            !agy_tray_overflow_row(row)
        }
    })?;
    if !has_entry || !rule.chars().all(|ch| ch == '─') {
        return None;
    }
    let (footer_idx, _) = below.next()?;
    Some((Some(after_composer..rule_idx), footer_idx))
}

pub(super) fn agy_footer_index(
    rows: &[String],
    composer_start: usize,
    after_composer: usize,
) -> Option<usize> {
    agy_tray_and_footer(rows, composer_start, after_composer).map(|(_, footer_idx)| footer_idx)
}

fn is_agy_horizontal_rule(row: &str) -> bool {
    row.chars().count() >= 10 && row.chars().all(|ch| ch == '─')
}

/// A live AGY background task / subagent tray bounded by horizontal rules and
/// followed by an AGY status footer can appear even when the editable composer
/// is scrolled out or absent. Return the tray row range and its footer index.
pub(super) fn standalone_agy_tray_and_footer(rows: &[String]) -> Option<(Range<usize>, usize)> {
    let mut non_empty = rows
        .iter()
        .enumerate()
        .map(|(index, row)| (index, plain(row)))
        .filter(|(_, row)| !row.is_empty());
    let mut open_rule = None;
    let mut last_match = None;
    while let Some((index, row)) = non_empty.next() {
        if is_agy_horizontal_rule(row) {
            open_rule = Some(index);
            continue;
        }
        let Some(top_rule) = open_rule else {
            continue;
        };
        if !agy_tray_row(row) {
            open_rule = None;
            continue;
        }
        let mut has_entry = agy_tray_entry_row(row);
        let Some((close_rule, close_text)) = non_empty.find(|(_, row)| {
            if agy_tray_entry_row(row) {
                has_entry = true;
                false
            } else {
                !agy_tray_overflow_row(row)
            }
        }) else {
            break;
        };
        if !has_entry || !is_agy_horizontal_rule(close_text) {
            open_rule = None;
            continue;
        }
        let Some((footer_idx, footer_text)) = non_empty.next() else {
            break;
        };
        if is_agy_status_footer(footer_text) {
            last_match = Some((top_rule + 1..close_rule, footer_idx));
            open_rule = None;
        } else {
            open_rule = is_agy_horizontal_rule(footer_text).then_some(footer_idx);
        }
    }
    last_match
}
