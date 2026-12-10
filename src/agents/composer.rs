//! Codex composer boundaries shared by dialog, submission and launch detection.
pub(crate) const CODEX_EMPTY_COMPOSER_PLACEHOLDERS: [&str; 2] = [
    "Ask Codex to do anything",
    "Use /skills to list available skills",
];

pub(crate) fn is_empty_codex_composer(body: &str) -> bool {
    let body = body.trim();
    body.is_empty() || CODEX_EMPTY_COMPOSER_PLACEHOLDERS.contains(&body)
}

/// The last nonblank row can carry both hints and a right-aligned warning.
/// Identical text higher in the viewport can be part of a multiline draft.
pub(crate) fn codex_shortcuts_footer(rows: &[String]) -> Option<usize> {
    let index = rows.iter().rposition(|row| !row.trim().is_empty())?;
    let row = rows[index].trim_start();
    let hint = row.strip_prefix("← for agents · ").unwrap_or(row);
    hint.starts_with("? for shortcuts").then_some(index)
}
