//! Reading what the model answered (design §10.9).
//!
//! The pass asks for a JSON list and takes what it can read of the answer,
//! because a model that was asked for JSON still wraps it in a code fence,
//! says a word before it, or names a field another way. What cannot be read is
//! said, never guessed at: a comment that names no lines is refused with that
//! reason, and an answer with no list in it is an unreadable answer.

use lattice_core::domain::git_review::{CommentKind, Side};
use serde_json::Value;

/// An answer that holds no list to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unreadable;

/// One comment the model proposed, before any check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The file it is about; a call that reads one file may leave it out.
    pub path: Option<String>,
    pub side: Side,
    pub first: u32,
    pub last: u32,
    pub kind: CommentKind,
    pub body: String,
    pub suggestion: Option<String>,
}

/// What the model decided about one draft it was asked to check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// The draft's number in the question, from 1.
    pub n: usize,
    pub keep: bool,
}

/// The comments in `reply`: each one a finding, or the reason it cannot be
/// one. `Ok` with an empty list is an answer that says there is nothing to
/// comment on.
pub fn findings(reply: &str) -> Result<Vec<Result<Finding, String>>, Unreadable> {
    let items = list_in(reply, &["findings", "comments", "drafts", "issues"]).ok_or(Unreadable)?;
    Ok(items.iter().map(finding).collect())
}

/// The verdicts in `reply`, for a question about `asked` drafts. A verdict
/// naming a draft that was not asked about is dropped; a draft with no verdict
/// is the caller's to count as undecided.
pub fn verdicts(reply: &str, asked: usize) -> Result<Vec<Verdict>, Unreadable> {
    let items = list_in(reply, &["verdicts", "drafts", "results"]).ok_or(Unreadable)?;
    Ok(items
        .iter()
        .filter_map(|item| {
            let n = number(item.get("n").or_else(|| item.get("draft"))?)?;
            let n = usize::try_from(n)
                .ok()
                .filter(|n| (1..=asked).contains(n))?;
            // A word that is neither a yes nor a no decides nothing: the
            // draft is counted as not decided, not as dropped.
            let keep = match item.get("keep")? {
                Value::Bool(keep) => *keep,
                Value::String(word) => match word.trim().to_lowercase().as_str() {
                    "true" | "yes" | "keep" => true,
                    "false" | "no" | "drop" => false,
                    _ => return None,
                },
                _ => return None,
            };
            Some(Verdict { n, keep })
        })
        .collect())
}

/// The list the answer holds: the answer is one, or an object that holds one
/// under one of `keys`, or one comment on its own, or the same sits inside it
/// between prose and a fence.
///
/// Prose around the list may hold brackets of its own (`[src/a.rs]`, `[1]`,
/// a literal `[]`), so every opening bracket is tried, and the first complete
/// JSON value from it is read whatever follows. A list found that way must be
/// empty or hold a comment, so that `[1]` in a sentence is not mistaken for the
/// answer. An empty one is the answer only when no list that holds a comment
/// follows it: a `[]` quoted before the real list must not hide it.
fn list_in(reply: &str, keys: &[&str]) -> Option<Vec<Value>> {
    let whole = reply.trim();
    if let Some(items) = serde_json::from_str::<Value>(whole)
        .ok()
        .and_then(|value| list_of(value, keys))
    {
        return Some(items);
    }
    let mut empty_seen = false;
    // Where the last empty list ended: what lies inside it is not a list of
    // its own.
    let mut resume = 0;
    for (at, _) in whole.char_indices().filter(|(_, c)| matches!(c, '[' | '{')) {
        if at < resume {
            continue;
        }
        let Some(rest) = whole.get(at..) else {
            continue;
        };
        let mut values = serde_json::Deserializer::from_str(rest).into_iter::<Value>();
        let Some(Ok(value)) = values.next() else {
            continue;
        };
        let Some(items) = list_of(value, keys) else {
            continue;
        };
        if items.iter().any(Value::is_object) {
            return Some(items);
        }
        if items.is_empty() {
            empty_seen = true;
            resume = at + values.byte_offset();
        }
    }
    empty_seen.then(Vec::new)
}

/// The list `value` is, or holds under one of `keys`; or `value` alone, when
/// it is one comment.
fn list_of(value: Value, keys: &[&str]) -> Option<Vec<Value>> {
    match value {
        Value::Array(items) => Some(items),
        Value::Object(map) => {
            for key in keys {
                if let Some(Value::Array(items)) = map.get(*key) {
                    return Some(items.clone());
                }
            }
            // One comment on its own, not in a list.
            (map.contains_key("comment") || map.contains_key("body"))
                .then(|| vec![Value::Object(map)])
        }
        _ => None,
    }
}

fn finding(value: &Value) -> Result<Finding, String> {
    let Value::Object(map) = value else {
        return Err("it is not a comment".to_owned());
    };
    let text = |keys: &[&str]| -> Option<String> {
        keys.iter()
            .find_map(|key| map.get(*key))
            .and_then(Value::as_str)
            .map(|text| text.trim().to_owned())
            .filter(|text| !text.is_empty())
    };
    let body = text(&["comment", "body", "message", "text"])
        .ok_or_else(|| "it says nothing".to_owned())?;
    let side = match text(&["side"]) {
        None => Side::Head,
        Some(word) => Side::parse(&word.to_lowercase())
            .map_err(|_| format!("`{word}` is not a side: head or base"))?,
    };
    let (first, last) = lines_of(map)?;
    let kind = match text(&["kind", "type", "severity"]) {
        None => CommentKind::Comment,
        Some(word) => {
            let word = word.to_lowercase().replace(['-', ' '], "_");
            CommentKind::parse(&word).map_err(|_| format!("`{word}` is not a kind of comment"))?
        }
    };
    Ok(Finding {
        path: text(&["path", "file"]),
        side,
        first,
        last,
        kind,
        body,
        suggestion: map
            .get("suggestion")
            .and_then(Value::as_str)
            .filter(|suggestion| !suggestion.trim().is_empty())
            .map(str::to_owned),
    })
}

/// The first and last line of a comment: `start_line` and `end_line`, `line`,
/// or `lines` as `11-12`.
fn lines_of(map: &serde_json::Map<String, Value>) -> Result<(u32, u32), String> {
    let line = |keys: &[&str]| -> Option<u32> {
        keys.iter()
            .find_map(|key| map.get(*key))
            .and_then(number)
            .and_then(|line| u32::try_from(line).ok())
    };
    if let Some(first) = line(&["start_line", "line", "start", "first_line"]) {
        let last = line(&["end_line", "end", "last_line"]).unwrap_or(first);
        return Ok((first, last));
    }
    if let Some(range) = map.get("lines").and_then(Value::as_str) {
        let (first, last) = range.split_once(['-', '–']).unwrap_or((range, range));
        if let (Ok(first), Ok(last)) = (first.trim().parse(), last.trim().parse()) {
            return Ok((first, last));
        }
    }
    Err("it names no lines".to_owned())
}

/// A whole number, written as one or as text.
fn number(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
#[path = "reply_tests.rs"]
mod tests;
