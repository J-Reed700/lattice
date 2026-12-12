//! Positions and suggestions in each forge's own words (design §11.5).
//!
//! The domain describes where a comment goes as a forge-neutral
//! `DiffPosition`: a path and a pair of line points, each with the numbers
//! the line has. This module spells that for GitHub (`line`, `side`,
//! `start_line`, `start_side`, `subject_type`) and for GitLab (a `position`
//! with the three `diff_refs` commits, old and new numbers, and for a range
//! a `line_range` whose ends carry a `line_code`), and does the same for a
//! suggested replacement, whose fence differs between them.
//!
//! The domain knows nothing of any of this. The reverse direction, an
//! imported forge position as a `DiffPosition`, lives with each adapter's
//! mapping, which has the forge's JSON in hand; the suggestion parser is
//! here because both forges' fences are read the same way.

use lattice_core::application::ports::forge::CrRevisions;
use lattice_core::domain::git_review::forge_position::{DiffPosition, LinePoint, PositionTarget};
use lattice_core::domain::git_review::{text_lines, LineSpan};
use lattice_core::shared::error::{AppError, Result};
use serde::Serialize;
use serde_json::{json, Map, Value};

// --- GitHub ------------------------------------------------------------

/// Where a GitHub review comment goes. The fields are the ones GitHub's
/// review-comment endpoints take, and only those that apply are sent.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub(crate) struct GithubLocation {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_side: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject_type: Option<&'static str>,
}

/// GitHub's spelling of `position`.
///
/// A line is its new number on `RIGHT` when it has one, which includes an
/// unchanged line; a removed line is its old number on `LEFT`. A range has
/// `start_line` and `start_side` for its first line and `line` and `side`
/// for its last. A file comment is `subject_type: file`.
pub(crate) fn github_location(position: &DiffPosition) -> Result<GithubLocation> {
    let path = position.path.as_str().to_owned();
    match position.target {
        PositionTarget::File => Ok(GithubLocation {
            path,
            subject_type: Some("file"),
            ..GithubLocation::default()
        }),
        PositionTarget::Lines { start, end } => {
            let (line, side) = github_point(end)?;
            let first = github_point(start)?;
            let is_range = first != (line, side);
            Ok(GithubLocation {
                path,
                line: Some(line),
                side: Some(side),
                start_line: is_range.then_some(first.0),
                start_side: is_range.then_some(first.1),
                subject_type: None,
            })
        }
    }
}

fn github_point(point: LinePoint) -> Result<(u32, &'static str)> {
    match (point.new_line, point.old_line) {
        (Some(new), _) => Ok((new, "RIGHT")),
        (None, Some(old)) => Ok((old, "LEFT")),
        (None, None) => Err(missing_line()),
    }
}

fn missing_line() -> AppError {
    AppError::InvalidInput("A comment on lines needs a line number".into())
}

// --- GitLab ------------------------------------------------------------

/// GitLab's `position` for a diff note or draft note.
///
/// The three commits are the change request's `diff_refs`. Both file paths
/// are named (the same when the file wasn't renamed). A line carries the
/// number it has on each side; an unchanged line has both. A range also gets
/// a `line_range` whose ends carry a `line_code`.
pub(crate) fn gitlab_position(position: &DiffPosition, refs: &CrRevisions) -> Result<Value> {
    let new_path = position.path.as_str();
    let old_path = position
        .old_path
        .as_ref()
        .map_or(new_path, |old_path| old_path.as_str());
    let mut object = Map::new();
    object.insert("base_sha".into(), json!(refs.base.as_str()));
    object.insert("start_sha".into(), json!(refs.start.as_str()));
    object.insert("head_sha".into(), json!(refs.head.as_str()));
    object.insert("old_path".into(), json!(old_path));
    object.insert("new_path".into(), json!(new_path));
    match position.target {
        PositionTarget::File => {
            object.insert("position_type".into(), json!("file"));
        }
        PositionTarget::Lines { start, end } => {
            if start.old_line.is_none() && start.new_line.is_none()
                || end.old_line.is_none() && end.new_line.is_none()
            {
                return Err(missing_line());
            }
            object.insert("position_type".into(), json!("text"));
            insert_numbers(&mut object, end);
            let same_line = start.old_line == end.old_line && start.new_line == end.new_line;
            if !same_line {
                object.insert(
                    "line_range".into(),
                    json!({
                        "start": gitlab_range_end(new_path, start),
                        "end": gitlab_range_end(new_path, end),
                    }),
                );
            }
        }
    }
    Ok(Value::Object(object))
}

fn insert_numbers(object: &mut Map<String, Value>, point: LinePoint) {
    if let Some(old) = point.old_line {
        object.insert("old_line".into(), json!(old));
    }
    if let Some(new) = point.new_line {
        object.insert("new_line".into(), json!(new));
    }
}

/// One end of a `line_range`: its `line_code`, its type (`new` for an added
/// line, otherwise `old`, as GitLab's API documents) and its numbers.
fn gitlab_range_end(path: &str, point: LinePoint) -> Value {
    let mut end = Map::new();
    end.insert(
        "line_code".into(),
        json!(line_code(path, point.old_line, point.new_line)),
    );
    let kind = if point.old_line.is_none() {
        "new"
    } else {
        "old"
    };
    end.insert("type".into(), json!(kind));
    insert_numbers(&mut end, point);
    Value::Object(end)
}

/// GitLab's `line_code` for a line: the SHA-1 of the file's path, then the
/// old and the new line number, joined by `_`. A side the line isn't on is
/// written 0. The API reference doesn't define the code; this is the shape
/// GitLab's own payloads have, and an ignored live test checks it.
pub(crate) fn line_code(path: &str, old: Option<u32>, new: Option<u32>) -> String {
    let mut hasher = sha1_smol::Sha1::new();
    hasher.update(path.as_bytes());
    format!(
        "{}_{}_{}",
        hasher.digest(),
        old.unwrap_or(0),
        new.unwrap_or(0)
    )
}

/// A multi-line comment GitLab wouldn't take, sent as a comment on its last
/// line with the span said in words (design §11.5).
pub(crate) fn quoted_span(position: &DiffPosition) -> Option<String> {
    let PositionTarget::Lines { start, end } = position.target else {
        return None;
    };
    let side = start.side;
    let (first, last) = (start.line_on(side)?, end.line_on(side)?);
    (first != last).then(|| format!("On lines {first} to {last}:\n\n"))
}

/// The same position with its first line set to its last: where the
/// degraded comment goes.
pub(crate) fn last_line_only(position: &DiffPosition) -> DiffPosition {
    let target = match position.target {
        PositionTarget::Lines { end, .. } => PositionTarget::Lines { start: end, end },
        PositionTarget::File => PositionTarget::File,
    };
    DiffPosition {
        path: position.path.clone(),
        old_path: position.old_path.clone(),
        target,
    }
}

// --- Suggestions -------------------------------------------------------

/// The lines of the new version a suggestion on `position` would replace.
/// A suggestion is a replacement for new lines, so a file comment, or a
/// range with a removed line at an end, can't carry one.
pub(crate) fn suggestible_lines(position: &DiffPosition) -> Result<LineSpan> {
    position.head_lines().ok_or_else(|| {
        AppError::InvalidInput(
            "A suggestion replaces lines of the new version, so it needs a comment on lines that exist there".into(),
        )
    })
}

/// A GitHub suggestion: a fenced block that replaces the commented lines.
pub(crate) fn github_suggestion(replacement: &str) -> String {
    fenced("suggestion", replacement)
}

/// A GitLab suggestion for `lines` lines. The comment sits on the range's
/// last line, so the block names how many lines above it are replaced too:
/// `suggestion:-N+0`, with N one less than the span (`suggestion` for one
/// line).
pub(crate) fn gitlab_suggestion(replacement: &str, lines: LineSpan) -> String {
    let above = lines.count().saturating_sub(1);
    let info = if above == 0 {
        "suggestion".to_owned()
    } else {
        format!("suggestion:-{above}+0")
    };
    fenced(&info, replacement)
}

/// `replacement`'s lines in a fence long enough that nothing inside closes it.
fn fenced(info: &str, replacement: &str) -> String {
    let body: Vec<&str> = text_lines(replacement).collect();
    let longest_run = body
        .iter()
        .map(|line| longest_backtick_run(line))
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(longest_run.saturating_add(1).max(3));
    let mut block = format!("{fence}{info}\n");
    for line in body {
        block.push_str(line);
        block.push('\n');
    }
    block.push_str(&fence);
    block
}

fn longest_backtick_run(line: &str) -> usize {
    let (mut longest, mut run) = (0usize, 0usize);
    for character in line.chars() {
        if character == '`' {
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    longest
}

/// `body` followed by the suggestion block, a blank line between.
pub(crate) fn append_suggestion(body: &str, block: &str) -> String {
    if body.trim().is_empty() {
        block.to_owned()
    } else {
        format!("{}\n\n{block}", body.trim_end())
    }
}

/// A comment's text with its first suggestion block taken out, and that
/// block's lines, each ending in a newline (none at all for a suggestion to
/// delete the lines). Both forges' fences are read: ```` ```suggestion ````
/// and ```` ```suggestion:-N+M ````. Blocks inside other code fences are
/// part of that code, not suggestions. A comment with no suggestion comes
/// back unchanged.
pub(crate) fn split_suggestion(body: &str) -> (String, Option<String>) {
    let (text, suggestion) = split_suggestion_spanned(body);
    (text, suggestion.map(|suggestion| suggestion.lines))
}

/// A suggestion block read out of a comment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParsedSuggestion {
    /// The block's lines, each ending in a newline.
    pub lines: String,
    /// How many lines above the commented one the block replaces: the `N` of
    /// GitLab's `suggestion:-N+M`; 0 for a plain `suggestion`.
    pub above: u32,
    /// How many lines below it: the `M`.
    pub below: u32,
}

/// [`split_suggestion`] with the range the fence names, which GitLab's lets
/// reach beyond the commented line.
pub(crate) fn split_suggestion_spanned(body: &str) -> (String, Option<ParsedSuggestion>) {
    let lines: Vec<&str> = body
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    let mut index = 0;
    while let Some(line) = lines.get(index) {
        let Some(fence) = opening_fence(line) else {
            index += 1;
            continue;
        };
        let mut inner: Vec<&str> = Vec::new();
        let mut cursor = index + 1;
        let mut closed = false;
        while let Some(candidate) = lines.get(cursor) {
            cursor += 1;
            if closes(candidate, &fence) {
                closed = true;
                break;
            }
            inner.push(*candidate);
        }
        let Some((above, below)) = suggestion_range(&fence.info) else {
            // Some other code block: its lines are not looked into.
            index = if closed { cursor } else { lines.len() };
            continue;
        };
        let before = lines.get(..index).unwrap_or_default();
        let after = lines.get(cursor..).unwrap_or_default();
        let suggestion = ParsedSuggestion {
            lines: inner.iter().map(|line| format!("{line}\n")).collect(),
            above,
            below,
        };
        return (join_around_block(before, after), Some(suggestion));
    }
    (body.to_owned(), None)
}

/// What was said before and after a taken-out block, as one text: the blank
/// lines that framed the block gone, one left between the two parts.
fn join_around_block(before: &[&str], after: &[&str]) -> String {
    let is_blank = |line: &&str| line.trim().is_empty();
    let before_end = before
        .iter()
        .rposition(|line| !is_blank(line))
        .map_or(0, |at| at + 1);
    let after_start = after
        .iter()
        .position(|line| !is_blank(line))
        .unwrap_or(after.len());
    let before = before.get(..before_end).unwrap_or_default();
    let after = after.get(after_start..).unwrap_or_default();
    let mut kept: Vec<&str> = before.to_vec();
    if !before.is_empty() && !after.is_empty() {
        kept.push("");
    }
    kept.extend_from_slice(after);
    kept.join("\n").trim().to_owned()
}

struct Fence {
    character: char,
    length: usize,
    info: String,
}

/// A line that opens a fenced code block: up to three spaces, then three or
/// more backticks or tildes, then an info string (which can't hold a
/// backtick after a backtick fence).
fn opening_fence(line: &str) -> Option<Fence> {
    let trimmed = strip_indent(line)?;
    let character = trimmed.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let length = trimmed.chars().take_while(|c| *c == character).count();
    if length < 3 {
        return None;
    }
    let info = trimmed.get(length..)?.trim();
    if character == '`' && info.contains('`') {
        return None;
    }
    Some(Fence {
        character,
        length,
        info: info.to_owned(),
    })
}

/// Whether `line` closes `fence`: the same character at least as many
/// times, and nothing else.
fn closes(line: &str, fence: &Fence) -> bool {
    let Some(trimmed) = strip_indent(line) else {
        return false;
    };
    let run = trimmed
        .chars()
        .take_while(|c| *c == fence.character)
        .count();
    run >= fence.length
        && trimmed
            .get(run..)
            .is_some_and(|rest| rest.trim().is_empty())
}

/// The line without up to three leading spaces; `None` if it has more.
fn strip_indent(line: &str) -> Option<&str> {
    let trimmed = line.trim_start_matches(' ');
    (line.len() - trimmed.len() <= 3).then_some(trimmed)
}

/// The lines above and below the commented one that a fence's info string
/// says to replace: `suggestion` is (0, 0), `suggestion:-N+M` is (N, M), and
/// anything else is not a suggestion.
fn suggestion_range(info: &str) -> Option<(u32, u32)> {
    let rest = info.strip_prefix("suggestion")?;
    if rest.is_empty() {
        return Some((0, 0));
    }
    let (above, below) = rest.strip_prefix(":-")?.split_once('+')?;
    let number = |text: &str| {
        text.bytes()
            .all(|byte| byte.is_ascii_digit())
            .then(|| text.parse::<u32>().ok())
            .flatten()
    };
    Some((number(above)?, number(below)?))
}

#[cfg(test)]
#[path = "positions_tests.rs"]
mod tests;
