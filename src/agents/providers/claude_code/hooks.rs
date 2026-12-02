//! Claude observation hooks and provider-input normalization.

use super::statusline;
use crate::agents::providers::launch::project_root;
use crate::agents::providers::{
    hook_json::{self, HookContext, HookContract},
    spool::{field, optional_text, Parsed},
    ProviderKind,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Install capture only in the launch's settings file. Claude needs no project
/// hook consent; the user's settings and project hook files are left intact.
pub(crate) fn install(context: &HookContext, cwd: &Path) -> Result<PathBuf, String> {
    let settings = context.spool.join("claude-settings.json");
    hook_json::install_hooks(
        &settings,
        HookContract::for_provider(ProviderKind::ClaudeCode),
        &context.binary,
    )?;
    statusline::install(&context.spool, &project_root(cwd), &context.binary)
        .map_err(|e| e.to_string())?;
    Ok(settings)
}

/// Decode facts only; session ownership and reply settlement remain callers'
/// decisions. Required fields retain the frozen parser's error ordering.
pub(crate) fn parse(value: &Value) -> Result<Parsed, String> {
    let event = field(value, "hook_event_name")?;
    if value.get("agent_id").is_some_and(|v| !v.is_null()) {
        return Ok(Parsed::Ignore);
    }
    if event.starts_with("Subagent") {
        return Ok(Parsed::Ignore);
    }
    let session = field(value, "session_id")?;
    if event == "SessionStart" {
        return Ok(Parsed::Session {
            session,
            source: value
                .get("source")
                .and_then(Value::as_str)
                .map(str::to_owned),
        });
    }
    let turn = field(value, "prompt_id")?;
    match event.as_str() {
        "UserPromptSubmit" => {
            let prompt = field(value, "prompt")?;
            Ok(Parsed::Started {
                session,
                turn,
                prompt: unwrap_claude_paste(prompt),
            })
        }
        "Stop"
            if optional_text(value, "last_assistant_message")?
                .trim()
                .is_empty()
                && claude_turn_awaits_background(value) =>
        {
            Ok(Parsed::BackgroundPending { session, turn })
        }
        "Stop" => Ok(Parsed::Final {
            session,
            turn,
            text: optional_text(value, "last_assistant_message")?,
        }),
        "StopFailure" => Ok(Parsed::Failure {
            session,
            turn,
            message: "Provider turn failed; inspect its terminal.".into(),
            error: Some(claude_api_error(value)),
        }),
        _ => Err(format!("Unsupported Bus hook event {event}")),
    }
}

/// Longest provider error text Bus keeps for a reason and the agent's error.
const API_ERROR_MAX_CHARS: usize = 300;

/// Claude Code fires StopFailure when an API error ends a turn. Measured on
/// 2.1.296: `last_assistant_message` is the "API Error: ..." text it shows
/// (and records as a synthetic transcript message), `error` its category,
/// e.g. `server_error`. Kept to one bounded line for statuses and logs.
fn claude_api_error(value: &Value) -> String {
    let text = |key| {
        value
            .get(key)
            .and_then(Value::as_str)
            .map(|text| text.split_whitespace().collect::<Vec<_>>().join(" "))
            .filter(|text| !text.is_empty())
    };
    let (message, category) = (text("last_assistant_message"), text("error"));
    let message = match message {
        Some(message) if message.chars().count() > API_ERROR_MAX_CHARS => {
            let cut: String = message.chars().take(API_ERROR_MAX_CHARS).collect();
            format!("{}…", cut.trim_end())
        }
        Some(message) => message,
        None => return category.unwrap_or_else(|| "unknown".into()),
    };
    match category {
        Some(category) => format!("{message} ({category})"),
        None => message,
    }
}

/// Unwrap only one complete terminal paste frame, preserving leading image
/// placeholders and every byte of the submitted text. Other input is literal.
fn unwrap_claude_paste(prompt: String) -> String {
    let placeholders = claude_image_placeholders(&prompt).0;
    let (images, body) = prompt.split_at(placeholders);
    match claude_complete_paste_body(body) {
        Some(text) => format!("{images}{text}"),
        None => prompt,
    }
}

pub(crate) fn claude_complete_paste_body(body: &str) -> Option<&str> {
    let framed = body.trim_matches(|character: char| character.is_ascii_whitespace());
    let rest = framed.strip_prefix("<pasted_content id=\"")?;
    let (id, rest) = rest.split_once("\">\n")?;
    if id.is_empty() || id.contains(['"', '<', '>', '\n']) {
        return None;
    }
    rest.strip_suffix(&format!("\n</pasted_content id=\"{id}\">"))
}

/// A complete leading paste can coexist with text typed beside its atomic
/// composer element. Return that paste as a correlation candidate; callers
/// must still match its entire body to their owned submission, never a substring.
pub(crate) fn claude_paste_candidate(prompt: &str) -> Option<String> {
    let placeholders = claude_image_placeholders(prompt).0;
    let (images, body) = prompt.split_at(placeholders);
    let framed = body.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let rest = framed.strip_prefix("<pasted_content id=\"")?;
    let (id, rest) = rest.split_once("\">\n")?;
    if id.is_empty() || id.contains(['"', '<', '>', '\n']) {
        return None;
    }
    let (text, suffix) = rest.split_once(&format!("\n</pasted_content id=\"{id}\">"))?;
    if text.contains("<pasted_content")
        || text.contains("</pasted_content")
        || suffix.contains("<pasted_content")
        || suffix.contains("</pasted_content")
    {
        return None;
    }
    Some(format!("{images}{text}"))
}

/// Byte length and count of consecutive leading `[Image #N]` placeholders.
/// One ASCII space may separate two valid placeholders.
pub(crate) fn claude_image_placeholders(prompt: &str) -> (usize, usize) {
    image_placeholder_prefixes(prompt, true)
        .last()
        .unwrap_or_default()
}

/// Byte length and image count at each valid leading placeholder boundary.
pub(crate) fn image_placeholder_prefixes(
    prompt: &str,
    allow_spaces: bool,
) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut candidate = prompt;
    let mut count = 0;
    std::iter::from_fn(move || {
        let digits = candidate.strip_prefix("[Image #")?;
        let end = digits.find(']')?;
        if end == 0 || !digits[..end].bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let rest = &digits[end + 1..];
        candidate = if allow_spaces {
            rest.strip_prefix(' ').unwrap_or(rest)
        } else {
            rest
        };
        count += 1;
        Some((prompt.len() - rest.len(), count))
    })
}

/// Claude Code lifts quoted image paths, unquoted absolute PNG paths, and a
/// shell-escaped absolute PNG line (a macOS screenshot paste) alone or after
/// a caption into attachments. Its composer and submit hook show one
/// `[Image #N]` placeholder per image first (N counts the session's images),
/// followed by the remaining lines with blank ones dropped. Returns how many
/// lines of `typed` it lifts and the text left behind.
pub(crate) fn claude_lifted_images(typed: &str) -> (usize, String) {
    lifted_images(&split_quoted_attachment_lines(typed), true)
}

/// Bus renders its attachments as a row of individually quoted paths. Claude
/// moves the images to chips and displays the remaining paths on separate rows.
pub(crate) fn split_quoted_attachment_lines(text: &str) -> std::borrow::Cow<'_, str> {
    if !text.contains("\" \"") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut changed = false;
    let lines = text
        .split('\n')
        .flat_map(|line| {
            if let Some(paths) = quoted_attachment_paths(line) {
                changed = true;
                paths
            } else {
                vec![line]
            }
        })
        .collect::<Vec<_>>();
    if changed {
        std::borrow::Cow::Owned(lines.join("\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn quoted_attachment_paths(mut line: &str) -> Option<Vec<&str>> {
    let mut paths = Vec::new();
    loop {
        let body = line.strip_prefix('"')?;
        let mut escaped = false;
        let end = body.char_indices().find_map(|(index, ch)| {
            if std::mem::take(&mut escaped) {
                return None;
            }
            escaped = ch == '\\';
            (ch == '"').then_some(index)
        })?;
        if !Path::new(&body[..end]).is_absolute() {
            return None;
        }
        let (path, rest) = line.split_at(end + 2);
        paths.push(path);
        if rest.is_empty() {
            return (paths.len() > 1).then_some(paths);
        }
        line = rest.strip_prefix(' ')?;
    }
}

/// Other providers retain the historical quoted-path equivalence only.
pub(crate) fn lifted_images(typed: &str, unquoted_png: bool) -> (usize, String) {
    let mut lifted = 0;
    let remaining = typed
        .split('\n')
        .filter_map(|line| {
            let text = image_line_text(line, unquoted_png).map_or(line, |text| {
                lifted += 1;
                text
            });
            (!text.trim().is_empty()).then_some(text)
        })
        .collect::<Vec<_>>()
        .join("\n");
    (lifted, remaining)
}

/// Successful reads become leading chips; failed reads retain their exact path
/// lines among the text. Account for each expected path once before matching
/// the remaining text, including when successes and failures are interleaved.
pub(crate) fn claude_text_after_image_reads(
    images: usize,
    body: &str,
    typed: &str,
) -> Option<String> {
    let expanded = split_quoted_attachment_lines(typed);
    if matches!(expanded, std::borrow::Cow::Owned(_)) {
        text_after_image_reads(
            images,
            &split_quoted_attachment_lines(body),
            &expanded,
            true,
        )
    } else {
        text_after_image_reads(images, body, typed, true)
    }
}

pub(crate) fn text_after_image_reads(
    images: usize,
    body: &str,
    typed: &str,
    unquoted_png: bool,
) -> Option<String> {
    let mut unread: Vec<_> = typed
        .lines()
        .filter(|line| image_line_text(line, unquoted_png).is_some())
        .collect();
    if images == 0 || images > unread.len() {
        return None;
    }
    let mut text = Vec::new();
    for line in body.lines() {
        let remaining = if let Some(caption) = image_line_text(line, unquoted_png) {
            let index = unread.iter().position(|path| *path == line)?;
            unread.remove(index);
            caption
        } else {
            line
        };
        if !remaining.trim().is_empty() {
            text.push(remaining);
        }
    }
    (images == unread.len()).then(|| text.join("\n"))
}

/// Text left after one image path is read. Measured caption form on 2.1.310:
/// `Dialog screenshot: /absolute/fixture.png` becomes `Dialog screenshot:`.
/// Keep the full line as the failed-read identity; never delete a substring
/// merely because it resembles a path or an arbitrary part of the body.
fn image_line_text(line: &str, unquoted_png: bool) -> Option<&str> {
    if is_quoted_image_path(line) {
        return Some("");
    }
    if !unquoted_png {
        return None;
    }
    if is_unquoted_png_path(line) || is_shell_escaped_png_line(line) {
        return Some("");
    }
    let (caption, path) = line.rsplit_once(": ")?;
    (!caption.trim().is_empty() && is_unquoted_png_path(path))
        .then_some(&line[..line.len() - path.len() - 1])
}

/// Measured with Claude Code 2.1.310. Keep prose, relative paths, whitespace
/// and quote-bearing lines literal; durable callbacks cannot rely on stat.
fn is_unquoted_png_path(line: &str) -> bool {
    is_unquoted_absolute_path(line)
        && Path::new(line)
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
}

fn is_unquoted_absolute_path(text: &str) -> bool {
    Path::new(text).is_absolute()
        && !text
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '\\'))
}

/// A pasted macOS screenshot is one shell word: backslash-escaped ASCII
/// spaces, a trailing paste space, and U+202F left intact before AM/PM.
/// Claude reads that word and replaces the whole line with a leading chip.
/// An escaped path inside a sentence stays text. A backslash that does not
/// escape a space stays literal, so `/tmp/one\image.png` is not this form.
fn is_shell_escaped_png_line(line: &str) -> bool {
    let trimmed = line.trim_end_matches(' ');
    if !trimmed.contains("\\ ") || !backslash_escapes_only_spaces(trimmed) {
        return false;
    }
    let Ok(tokens) = crate::agents::providers::launch::parse_path_tokens(trimmed) else {
        return false;
    };
    let [token] = tokens.as_slice() else {
        return false;
    };
    let path = Path::new(token.as_str());
    path.is_absolute()
        && !token
            .chars()
            .any(|character| matches!(character, '"' | '\'' | '\\' | '\n' | '\r'))
        && path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
}

fn backslash_escapes_only_spaces(line: &str) -> bool {
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character == '\\' && characters.next() != Some(' ') {
            return false;
        }
    }
    true
}

/// When lifting images, Claude can move an inline file path or a standalone
/// slash onto a new line. Match only the observed separator changes and keep
/// the token and surrounding text exact.
pub(crate) fn claude_text_matches(mut actual: &str, expected: &str) -> bool {
    let mut copied = 0;
    for (index, _) in expected.match_indices(" /") {
        let token = &expected[index + 1..];
        if expected[..index].ends_with('\\')
            || !(token.starts_with("/ ")
                || escaped_png_token(token)
                || unquoted_file_before_ideographic_full_stop(token))
        {
            continue;
        }
        let Some(tail) = actual.strip_prefix(&expected[copied..index]) else {
            return false;
        };
        let Some(tail) = tail.strip_prefix(' ').or_else(|| tail.strip_prefix('\n')) else {
            return false;
        };
        actual = tail;
        copied = index + 1;
    }
    actual == &expected[copied..]
}

fn unquoted_file_before_ideographic_full_stop(text: &str) -> bool {
    let Some(end) = text.find(|c: char| c.is_ascii_whitespace() || c == '。') else {
        return false;
    };
    let (path, ending) = text.split_at(end);
    ending.strip_prefix(' ').unwrap_or(ending).starts_with('。')
        && is_unquoted_absolute_path(path)
        && Path::new(path)
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                !extension.is_empty() && extension.bytes().all(|byte| byte.is_ascii_alphanumeric())
            })
}

fn escaped_png_token(text: &str) -> bool {
    let mut end = text.len();
    let mut escaped_space = false;
    let mut characters = text.char_indices();
    while let Some((index, character)) = characters.next() {
        if character.is_ascii_whitespace() {
            end = index;
            break;
        }
        if character == '\\' {
            if characters.next().map(|(_, c)| c) != Some(' ') {
                return false;
            }
            escaped_space = true;
        } else if matches!(character, '"' | '\'') {
            return false;
        }
    }
    escaped_space
        && Path::new(&text[..end])
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
}

/// Whether `line` is exactly one path quoted the way Bus quotes attachments
/// (`"path"`, with `\\` and `\"` escaped), naming an image Claude Code attaches.
fn is_quoted_image_path(line: &str) -> bool {
    let Some(path) = line
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    else {
        return false;
    };
    let mut escaped = false;
    for character in path.chars() {
        match (escaped, character) {
            (false, '\\') => escaped = true,
            (false, '"') => return false,
            _ => escaped = false,
        }
    }
    std::path::Path::new(path)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            ["png", "jpg", "jpeg", "gif", "webp"]
                .iter()
                .any(|image| extension.eq_ignore_ascii_case(image))
        })
}

/// Background agents and session crons wake the turn again. Claude reports a
/// shell-only turn settled even while those unrelated shells remain running.
fn claude_turn_awaits_background(value: &Value) -> bool {
    let listed = |key: &str| value.get(key).and_then(Value::as_array);
    listed("session_crons").is_some_and(|crons| !crons.is_empty())
        || listed("background_tasks").is_some_and(|tasks| {
            tasks
                .iter()
                .any(|task| task.get("type").and_then(Value::as_str) != Some("shell"))
        })
}

/// The ids of the background shells a Claude `Stop` lists as running. Each one
/// that finishes wakes a turn of its own, whose `Stop` no longer lists it.
/// This inventory only guards wake ownership; it never delays an answer.
pub(crate) fn claude_running_shells(value: &Value) -> std::collections::BTreeSet<String> {
    value
        .get("background_tasks")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|task| {
            task.get("type").and_then(Value::as_str) == Some("shell")
                && task.get("status").and_then(Value::as_str) == Some("running")
        })
        .filter_map(|task| task.get("id").and_then(Value::as_str).map(str::to_owned))
        .collect()
}

/// Claude can submit a background notification inside an existing prompt turn.
/// Keep recognition of its complete envelope shared by binding and shell wakes.
pub(crate) fn task_notification_body(prompt: &str) -> Option<&str> {
    prompt
        .trim()
        .strip_prefix("<task-notification>")?
        .strip_suffix("</task-notification>")
}

/// Claude's recurring self reminders are independent turns, not continuations
/// answering Bus input. The transcript records their origin; prompt wording
/// alone is insufficient. None means the matching row is not available yet:
/// Claude may publish it only after UserPromptSubmit hooks have run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PromptOrigin {
    Scheduled,
    Human,
    Other,
}

pub(crate) fn prompt_origin(value: &Value) -> Option<PromptOrigin> {
    use std::io::{Read, Seek, SeekFrom};
    let ((session, turn), path) = value
        .get("session_id")
        .and_then(Value::as_str)
        .zip(value.get("prompt_id").and_then(Value::as_str))
        .zip(value.get("transcript_path").and_then(Value::as_str))?;
    let read = || -> std::io::Result<Option<PromptOrigin>> {
        if !std::fs::metadata(path)?.is_file() {
            return Ok(None);
        }
        let mut file = std::fs::File::open(path)?;
        const MAX_TAIL: u64 = 2 * 1024 * 1024;
        let offset = file.metadata()?.len().saturating_sub(MAX_TAIL);
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = Vec::new();
        file.take(MAX_TAIL).read_to_end(&mut bytes)?;
        let start = if offset == 0 {
            0
        } else {
            bytes
                .iter()
                .position(|byte| *byte == b'\n')
                .map_or(bytes.len(), |index| index + 1)
        };
        for line in bytes[start..].split(|byte| *byte == b'\n').rev() {
            let Ok(row) = serde_json::from_slice::<Value>(line) else {
                continue;
            };
            if row["type"] == "user"
                && row["sessionId"] == session
                && row["promptId"] == turn
                // Tool-result rows share the prompt id but do not describe
                // the input's origin. Keep looking for the submitted row.
                && row["promptSource"].is_string()
                && row["turnOrigin"].is_string()
            {
                return Ok(Some(
                    if row["promptSource"] == "typed" && row["turnOrigin"] == "human" {
                        PromptOrigin::Human
                    } else if row["isMeta"] == true
                        && row["promptSource"] == "system"
                        && row["turnOrigin"] == "scheduled"
                        && row["scheduledTaskId"]
                            .as_str()
                            .is_some_and(|id| !id.is_empty())
                    {
                        PromptOrigin::Scheduled
                    } else {
                        PromptOrigin::Other
                    },
                ));
            }
        }
        Ok(None)
    };
    read().ok().flatten()
}

#[cfg(test)]
#[path = "tests/hooks_test.rs"]
mod tests;
