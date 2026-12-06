//! Names as prose writes them: in square brackets, outside code.
//!
//! A name in what is taken for code is not found, so only certain code is
//! taken for it: the fenced blocks [`code_fences`] finds, and the inline spans
//! [`code_spans`] finds on one line, each closed there by a backtick run of
//! its opening run's length. A backtick run left open hides nothing. The reply
//! splitter (`model_contract/reply.rs`) reads code by a rule of its own: it
//! decides a stream as it arrives, before a span's closing run can.

use std::ops::Range;

use crate::shared::text::segmentation::{code_fences, code_spans, CodeFence};

/// The first square-bracketed group in the code-free parts of `text` whose
/// every token is a name `shown` accepts, as written: `[s1, s3]`. A token is
/// what lies between whitespace, commas, semicolons, hyphens, en dashes and
/// em dashes, so a bracket with any other token is no group of names:
/// `[Q1, Q3]`, `[s1 batch]`, `[]`.
pub(super) fn group_in(text: &str, shown: impl Fn(&str) -> bool) -> Option<String> {
    outside_code(text).into_iter().find_map(|part| {
        part.split('[').skip(1).find_map(|opened| {
            let (inner, _) = opened.split_once(']')?;
            let mut tokens = inner
                .split(separates)
                .filter(|token| !token.is_empty())
                .peekable();
            tokens.peek()?;
            tokens.all(&shown).then(|| format!("[{inner}]"))
        })
    })
}

/// Whether `written` ends one name of a group and starts the next.
fn separates(written: char) -> bool {
    written.is_whitespace() || matches!(written, ',' | ';' | '-' | '\u{2013}' | '\u{2014}')
}

/// The parts of `text` outside its fenced code blocks and inline code spans.
fn outside_code(text: &str) -> Vec<&str> {
    outside(text, code_fences(text).iter().map(CodeFence::whole))
        .into_iter()
        .flat_map(|part| outside(part, spans_by_line(part)))
        .collect()
}

/// The inline code spans of `text`, each opened and closed on one line, as
/// [`code_spans`] reads a line: a backtick left open on one line hides nothing
/// on the next.
fn spans_by_line(text: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        spans.extend(
            code_spans(line)
                .into_iter()
                .map(|span| start + span.start..start + span.end),
        );
        start += line.len();
    }
    spans
}

/// The pieces of `text` between `cuts`, which run in order and do not overlap.
fn outside(text: &str, cuts: impl IntoIterator<Item = Range<usize>>) -> Vec<&str> {
    let mut kept = Vec::new();
    let mut at = 0;
    for cut in cuts {
        kept.extend(text.get(at..cut.start));
        at = cut.end;
    }
    kept.extend(text.get(at..));
    kept
}
