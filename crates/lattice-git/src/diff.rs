//! The line diff every consumer shares (design §4.2, §6.6).
//!
//! Stats, anchors, the model's tools and the columns all read this one
//! result, so a line can't be "changed" in one place and "unchanged" in
//! another. The diff is imara-diff's histogram algorithm over the lines
//! `text_lines` defines (terminators are not part of a line's content), then
//! imara-diff's indent heuristic to place ambiguous blocks the way a person
//! would.
//!
//! How lines compare is the caller's choice (`DiffOptions`): trailing or all
//! whitespace can be ignored, and a `\r\n` against `\n` is a change only under
//! `Eol::Exact`. Line numbers always refer to the original lines, whatever was
//! ignored when comparing them. The indent heuristic reads the lines as they
//! were written, whatever was ignored when comparing them.

use crate::limits::{INLINE_BLOCK_LINES, INLINE_LINE_BYTES};
use imara_diff::{Algorithm, Diff, IndentHeuristic, IndentLevel, InternedInput, Interner, Token};
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::{
    line_count, text_lines, DiffOptions, Eol, InlineEdit, LineChange, LineMap, LineSpan, TextDiff,
    Whitespace,
};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

/// The `TextDiffPort` over imara-diff.
#[derive(Debug, Clone, Copy, Default)]
pub struct ImaraDiff;

impl ImaraDiff {
    pub const fn new() -> Self {
        Self
    }
}

impl TextDiffPort for ImaraDiff {
    fn diff(&self, old: &str, new: &str, options: &DiffOptions) -> TextDiff {
        let old_text = Lines::of(old, options.eol);
        let new_text = Lines::of(new, options.eol);
        let blocks = changed_blocks(&old_text, &new_text, options.whitespace);
        let Some(mut changes) = blocks.iter().map(line_change).collect::<Option<Vec<_>>>() else {
            return whole_file(old, new);
        };
        for (change, (before, after)) in changes.iter_mut().zip(&blocks) {
            change.inline = inline_edits(&old_text, &new_text, before, after);
        }
        let removed = blocks
            .iter()
            .map(|(before, _)| len(before))
            .fold(0u32, u32::saturating_add);
        let added = blocks
            .iter()
            .map(|(_, after)| len(after))
            .fold(0u32, u32::saturating_add);
        TextDiff {
            changes,
            added,
            removed,
            whitespace_only: !blocks.is_empty()
                && only_whitespace_differs(&old_text, &new_text, options),
        }
    }

    fn line_map(&self, old: &str, new: &str) -> LineMap {
        // A line survives when its content is the same, whitespace included.
        // How it ended doesn't count: a file that gained its final newline, or
        // went from CRLF to LF, still has every one of its lines.
        let old_text = Lines::of(old, Eol::Normalize);
        let new_text = Lines::of(new, Eol::Normalize);
        let blocks = changed_blocks(&old_text, &new_text, Whitespace::Exact);
        let map = blocks
            .iter()
            .map(line_change)
            .collect::<Option<Vec<_>>>()
            .and_then(|changes| {
                LineMap::from_changes(&changes, line_count(old), line_count(new)).ok()
            });
        match map {
            Some(map) => map,
            None => {
                // The gaps of a histogram diff always agree on both sides, so
                // this is a bug in the diff or in `text_lines`. An empty map
                // anchors nothing (every discussion reads as outdated), which
                // is wrong in a way a person can see and recover from.
                tracing::error!("the diff of two texts produced an inconsistent line map");
                LineMap::default()
            }
        }
    }
}

/// A text's lines as the diff reads them: `text_lines`' content, and for each
/// line how it ended.
struct Lines<'a> {
    content: Vec<&'a str>,
    /// One code per line; all zero unless line endings are compared exactly.
    endings: Vec<u8>,
}

const ENDING_NONE: u8 = 1;
const ENDING_LF: u8 = 2;
const ENDING_CRLF: u8 = 3;

impl<'a> Lines<'a> {
    fn of(text: &'a str, eol: Eol) -> Self {
        let content: Vec<&str> = text_lines(text).collect();
        let endings = match eol {
            Eol::Normalize => vec![0; content.len()],
            // The last line having no terminator at all is part of what
            // "byte for byte" means: git shows it as a change too.
            Eol::Exact => text
                .split_inclusive('\n')
                .map(|piece| match piece.strip_suffix('\n') {
                    None => ENDING_NONE,
                    Some(body) if body.ends_with('\r') => ENDING_CRLF,
                    Some(_) => ENDING_LF,
                })
                .collect(),
        };
        Self { content, endings }
    }

    fn get(&self, index: u32) -> Option<&'a str> {
        self.content.get(usize::try_from(index).ok()?).copied()
    }
}

/// What a line is compared by: its content as the whitespace mode reads it,
/// and its ending.
#[derive(PartialEq, Eq, Hash)]
struct LineKey<'a> {
    text: Cow<'a, str>,
    ending: u8,
}

fn is_blank(c: char) -> bool {
    c.is_ascii_whitespace() || c == '\u{b}'
}

fn normalized(line: &str, whitespace: Whitespace) -> Cow<'_, str> {
    match whitespace {
        Whitespace::Exact => Cow::Borrowed(line),
        Whitespace::IgnoreTrailing => Cow::Borrowed(line.trim_end_matches(is_blank)),
        Whitespace::IgnoreAll if line.chars().any(is_blank) => {
            Cow::Owned(line.chars().filter(|c| !is_blank(*c)).collect())
        }
        Whitespace::IgnoreAll => Cow::Borrowed(line),
    }
}

fn keys<'a>(text: &'a Lines<'a>, whitespace: Whitespace) -> impl Iterator<Item = LineKey<'a>> {
    text.content
        .iter()
        .enumerate()
        .map(move |(index, line)| LineKey {
            text: normalized(line, whitespace),
            ending: text.endings.get(index).copied().unwrap_or(0),
        })
}

/// The changed blocks as 0-based half-open line ranges on each side, in order.
fn changed_blocks(
    old: &Lines<'_>,
    new: &Lines<'_>,
    whitespace: Whitespace,
) -> Vec<(Range<u32>, Range<u32>)> {
    let mut input = InternedInput {
        before: Vec::new(),
        after: Vec::new(),
        interner: Interner::new(old.content.len().saturating_add(new.content.len())),
    };
    input.update_before(keys(old, whitespace));
    input.update_after(keys(new, whitespace));
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    // Indentation of the line as written, so a block of braces or a function
    // lands on the boundary a reader expects.
    let indents = Indents::of(&input, old, new);
    diff.postprocess_with_heuristic(&input, IndentHeuristic::new(|token| indents.level(token)));
    diff.hunks().map(|hunk| (hunk.before, hunk.after)).collect()
}

/// How far each line is indented, by the token the line was interned as.
///
/// The interner holds what lines are compared by, and with whitespace ignored
/// that has no indentation left. Each token is read as the first line that
/// became it was written. (Lines that compare equal but are indented
/// differently share a token, so those are read as the first of them: a guess
/// that is right far more often than reading no indentation at all.)
struct Indents<'a> {
    lines: HashMap<u32, &'a str>,
}

impl<'a> Indents<'a> {
    fn of(input: &InternedInput<LineKey<'_>>, old: &Lines<'a>, new: &Lines<'a>) -> Self {
        let mut lines = HashMap::new();
        for (token, line) in input
            .before
            .iter()
            .zip(&old.content)
            .chain(input.after.iter().zip(&new.content))
        {
            lines.entry(u32::from(*token)).or_insert(*line);
        }
        Self { lines }
    }

    fn level(&self, token: Token) -> IndentLevel {
        let line = self.lines.get(&u32::from(token)).copied().unwrap_or("");
        IndentLevel::for_ascii_line(line.bytes(), 8)
    }
}

fn len(range: &Range<u32>) -> u32 {
    range.end.saturating_sub(range.start)
}

/// A block's 1-based spans, or `None` for numbers no span can hold.
fn line_change((before, after): &(Range<u32>, Range<u32>)) -> Option<LineChange> {
    let span = |range: &Range<u32>| LineSpan::new(range.start.checked_add(1)?, len(range)).ok();
    Some(LineChange {
        old: span(before)?,
        new: span(after)?,
        inline: Vec::new(),
    })
}

/// The one change that is always right: everything became everything else.
/// Only reached if a block can't be numbered, which the diff never produces.
fn whole_file(old: &str, new: &str) -> TextDiff {
    tracing::error!("a line diff produced a block that can't be numbered");
    let (old_lines, new_lines) = (line_count(old), line_count(new));
    let span = |lines: u32| LineSpan::new(1, lines).ok();
    match (span(old_lines), span(new_lines)) {
        (Some(old_span), Some(new_span)) if old_lines > 0 || new_lines > 0 => TextDiff {
            changes: vec![LineChange {
                old: old_span,
                new: new_span,
                inline: Vec::new(),
            }],
            added: new_lines,
            removed: old_lines,
            whitespace_only: false,
        },
        _ => TextDiff::default(),
    }
}

/// Whether the texts differ only in whitespace: ignoring all of it, including
/// line endings, leaves nothing changed.
fn only_whitespace_differs(old: &Lines<'_>, new: &Lines<'_>, options: &DiffOptions) -> bool {
    if options.whitespace == Whitespace::IgnoreAll && options.eol == Eol::Normalize {
        // The diff just computed already ignored all of it, and it found changes.
        return false;
    }
    // No change is left exactly when the lines are the same ones in the same
    // order, so there is no diff to compute: the line contents carry no endings.
    old.content.len() == new.content.len()
        && old
            .content
            .iter()
            .zip(&new.content)
            .all(|(before, after)| without_blanks(before).eq(without_blanks(after)))
}

fn without_blanks(line: &str) -> impl Iterator<Item = char> + '_ {
    line.chars().filter(|c| !is_blank(*c))
}

/// Word-level edits for each line pair of a block whose two sides have the
/// same number of lines, up to the inline bound.
fn inline_edits(
    old: &Lines<'_>,
    new: &Lines<'_>,
    before: &Range<u32>,
    after: &Range<u32>,
) -> Vec<InlineEdit> {
    let count = len(before);
    let within_bound = usize::try_from(count).is_ok_and(|count| count <= INLINE_BLOCK_LINES);
    if count == 0 || count != len(after) || !within_bound {
        return Vec::new();
    }
    let mut edits = Vec::new();
    for offset in 0..count {
        let old_index = before.start.saturating_add(offset);
        let new_index = after.start.saturating_add(offset);
        let (Some(old_line), Some(new_line)) = (old.get(old_index), new.get(new_index)) else {
            continue;
        };
        edits.extend(line_pair_edits(
            old_index.saturating_add(1),
            old_line,
            new_index.saturating_add(1),
            new_line,
        ));
    }
    edits
}

fn line_pair_edits(old_number: u32, old: &str, new_number: u32, new: &str) -> Vec<InlineEdit> {
    if old == new || old.len() > INLINE_LINE_BYTES || new.len() > INLINE_LINE_BYTES {
        return Vec::new();
    }
    let old_tokens = tokens(old);
    let new_tokens = tokens(new);
    let mut input = InternedInput {
        before: Vec::new(),
        after: Vec::new(),
        interner: Interner::new(old_tokens.len().saturating_add(new_tokens.len())),
    };
    input.update_before(old_tokens.iter().copied());
    input.update_after(new_tokens.iter().copied());
    let mut diff = Diff::compute(Algorithm::Histogram, &input);
    diff.postprocess_no_heuristic(&input);
    let old_columns = utf16_columns(&old_tokens);
    let new_columns = utf16_columns(&new_tokens);
    diff.hunks()
        .filter_map(|hunk| {
            let column =
                |columns: &[u32], index: u32| columns.get(usize::try_from(index).ok()?).copied();
            Some(InlineEdit {
                old_line: old_number,
                old_from: column(&old_columns, hunk.before.start)?,
                old_to: column(&old_columns, hunk.before.end)?,
                new_line: new_number,
                new_from: column(&new_columns, hunk.after.start)?,
                new_to: column(&new_columns, hunk.after.end)?,
            })
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Word,
    Space,
    Other,
}

impl Class {
    fn of(c: char) -> Self {
        if c.is_alphanumeric() || c == '_' {
            Self::Word
        } else if c.is_whitespace() {
            Self::Space
        } else {
            Self::Other
        }
    }
}

/// A line as tokens that concatenate back to it: runs of word characters,
/// runs of whitespace, and every other character on its own.
fn tokens(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut run: Option<(usize, Class)> = None;
    for (index, c) in line.char_indices() {
        let class = Class::of(c);
        match run {
            Some((_, current)) if current == class && class != Class::Other => {}
            Some((from, _)) => {
                out.extend(line.get(from..index));
                run = Some((index, class));
            }
            None => run = Some((index, class)),
        }
    }
    if let Some((from, _)) = run {
        out.extend(line.get(from..));
    }
    out
}

/// Where each token starts, and where the last one ends, in UTF-16 code units:
/// an editor's columns. An emoji is two units, a CJK character one.
fn utf16_columns(tokens: &[&str]) -> Vec<u32> {
    let mut columns = Vec::with_capacity(tokens.len().saturating_add(1));
    let mut at = 0u32;
    columns.push(at);
    for token in tokens {
        let units = u32::try_from(token.encode_utf16().count()).unwrap_or(u32::MAX);
        at = at.saturating_add(units);
        columns.push(at);
    }
    columns
}

#[cfg(test)]
mod tests;
