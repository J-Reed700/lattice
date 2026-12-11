//! The check that a comment's quoted code is really there (design §10.6).
//!
//! A model drafting a comment names the code it means in backticks. If that
//! code isn't in the lines the comment is attached to, or the few around
//! them, the advice is about some other place and anchoring it here would
//! mislead the reader. The check is a plain string match, the same discipline
//! as checking that a note's quote is in its source: refuse with the reason,
//! and the model reads the lines again and retries.

use super::anchor::ANCHOR_CONTEXT_LINES;
use super::error::{DomainResult, GitReviewError};

/// How many missing quotes a refusal names, and how long each is shown.
const NAMED_SPANS: usize = 5;
const SHOWN_CHARS: usize = 80;

/// Refuses a comment `body` that quotes code the lines don't hold.
///
/// Every inline code span (code in single backticks) must appear verbatim,
/// once trimmed, in `anchor_lines` joined with `\n`, or in `context_lines`
/// joined the same way. `context_lines` are the lines around the anchored
/// ones, up to [`ANCHOR_CONTEXT_LINES`] each way; including the anchored lines
/// among them is harmless.
///
/// Not checked: code in a fenced block (three or more backticks or tildes on
/// a line of their own), since replacement code belongs in the comment's
/// suggestion and a fence is how a person writes an example that isn't a
/// quote; backticks with no partner, which are plain text; and spans in
/// double or longer backticks. A span ends on the line it starts on.
///
/// The refusal names the spans that are missing, so the model can quote what
/// is really there or move replacement code into `suggestion`.
pub fn check_quotes(body: &str, anchor_lines: &[&str], context_lines: &[&str]) -> DomainResult<()> {
    let spans = inline_spans(body);
    if spans.is_empty() {
        return Ok(());
    }
    let anchored = anchor_lines.join("\n");
    let around = context_lines.join("\n");
    let mut missing: Vec<&str> = Vec::new();
    for span in spans {
        if !anchored.contains(span) && !around.contains(span) && !missing.contains(&span) {
            missing.push(span);
        }
    }
    if missing.is_empty() {
        Ok(())
    } else {
        Err(refusal(&missing))
    }
}

fn refusal(missing: &[&str]) -> GitReviewError {
    let named = missing
        .iter()
        .take(NAMED_SPANS)
        .map(|span| format!("`{}`", clip(span)))
        .collect::<Vec<_>>()
        .join(", ");
    let unnamed = missing.len().saturating_sub(NAMED_SPANS);
    let and_more = if unnamed > 0 {
        format!(" and {unnamed} more")
    } else {
        String::new()
    };
    let (these, are) = if missing.len() == 1 {
        ("that", "isn't")
    } else {
        ("those", "aren't")
    };
    GitReviewError::Refused(format!(
        "The comment quotes {named}{and_more}, but {these} {are} in the lines it is attached to \
         or the {ANCHOR_CONTEXT_LINES} lines around them. Read those lines again and quote what \
         is there. Replacement code belongs in `suggestion`, not in the body."
    ))
}

fn clip(span: &str) -> String {
    if span.chars().count() <= SHOWN_CHARS {
        return span.to_owned();
    }
    let mut clipped: String = span.chars().take(SHOWN_CHARS).collect();
    clipped.push('…');
    clipped
}

/// A fence's opening: the character it is made of and how many it has.
#[derive(Debug, Clone, Copy)]
struct Fence {
    mark: u8,
    len: usize,
}

/// The fence a line opens or closes: up to three spaces of indent, then at
/// least three backticks or tildes, and what follows them.
fn fence_of(line: &str) -> Option<(Fence, &str)> {
    let trimmed = line.trim_start_matches(' ');
    if line.len().saturating_sub(trimmed.len()) > 3 {
        return None;
    }
    let mark = trimmed
        .bytes()
        .next()
        .filter(|b| *b == b'`' || *b == b'~')?;
    let len = trimmed.bytes().take_while(|b| *b == mark).count();
    if len < 3 {
        return None;
    }
    Some((Fence { mark, len }, trimmed.get(len..)?))
}

fn opens_fence(line: &str) -> Option<Fence> {
    let (fence, info) = fence_of(line)?;
    // A backtick fence's info string has no backtick: "```a```" is inline code.
    (fence.mark != b'`' || !info.contains('`')).then_some(fence)
}

fn closes_fence(open: Fence, line: &str) -> bool {
    fence_of(line).is_some_and(|(fence, rest)| {
        fence.mark == open.mark && fence.len >= open.len && rest.trim().is_empty()
    })
}

/// The single-backtick code spans of `body` outside fenced blocks, trimmed,
/// empty ones left out.
fn inline_spans(body: &str) -> Vec<&str> {
    let mut spans = Vec::new();
    let mut open: Option<Fence> = None;
    for line in body.lines() {
        match open {
            Some(fence) => {
                if closes_fence(fence, line) {
                    open = None;
                }
            }
            None => match opens_fence(line) {
                Some(fence) => open = Some(fence),
                None => spans_in(line, &mut spans),
            },
        }
    }
    spans
}

/// Pairs the backtick runs of one line as Markdown does: a run closes at the
/// next run of exactly its length, and a run with no partner is plain text.
/// Only the spans of one backtick are kept.
fn spans_in<'a>(line: &'a str, spans: &mut Vec<&'a str>) {
    let bytes = line.as_bytes();
    let mut at = 0;
    while let Some((start, len)) = next_run(bytes, at) {
        let inside = start.saturating_add(len);
        let mut search = inside;
        let mut close = None;
        while let Some((run, run_len)) = next_run(bytes, search) {
            if run_len == len {
                close = Some(run);
                break;
            }
            search = run.saturating_add(run_len);
        }
        let Some(close) = close else {
            at = inside;
            continue;
        };
        if len == 1 {
            if let Some(span) = line.get(inside..close).map(str::trim) {
                if !span.is_empty() {
                    spans.push(span);
                }
            }
        }
        at = close.saturating_add(len);
    }
}

/// The first run of backticks at or after `from`: where it starts and how
/// long it is.
fn next_run(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let rest = bytes.get(from..)?;
    let offset = rest.iter().position(|b| *b == b'`')?;
    let len = rest.iter().skip(offset).take_while(|b| **b == b'`').count();
    Some((from.saturating_add(offset), len))
}
