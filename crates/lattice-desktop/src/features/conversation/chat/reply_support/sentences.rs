//! Sentence splitting and chip-to-sentence assignment for reply support.

use std::ops::Range;

use lattice_core::shared::text::is_heading;
use lattice_core::shared::text::segmentation::CodeFence;

use super::super::reply_text::ReplyText;
use super::super::verification::lexical;

#[derive(Debug, Clone)]
pub(super) struct SentenceSpan {
    pub(super) range: Range<usize>,
    pub(super) ended_by_newline: bool,
    pub(super) has_words: bool,
    pub(super) in_fence: bool,
    pub(super) is_heading: bool,
}

pub(super) fn split_sentence_spans(
    reply: &ReplyText,
    fences: &[CodeFence],
    formulas: &[Range<usize>],
) -> Vec<SentenceSpan> {
    let protected: Vec<Range<usize>> = reply
        .references
        .iter()
        .map(|placed| placed.range.clone())
        .collect();
    let mut out = Vec::new();
    for (range, ended_by_newline) in
        lexical::split_sentence_spans_in(&reply.text, fences, formulas, &protected)
    {
        push_sentence_span(reply, range, ended_by_newline, fences, &mut out);
    }
    out
}

fn push_sentence_span(
    reply: &ReplyText,
    range: Range<usize>,
    ended_by_newline: bool,
    fences: &[CodeFence],
    out: &mut Vec<SentenceSpan>,
) {
    let Some(raw) = reply.text.get(range.clone()) else {
        return;
    };
    let has_ref = reply
        .references
        .iter()
        .any(|p| p.range.start >= range.start && p.range.end <= range.end);
    if raw.trim().is_empty() && !has_ref {
        return;
    }
    let plain = reply.without_references_in(range.clone());
    let has_words = plain.chars().any(char::is_alphanumeric);
    let in_fence = fences.iter().any(|fence| {
        let whole = fence.whole();
        range.start >= whole.start && range.end <= whole.end
    });
    out.push(SentenceSpan {
        range,
        ended_by_newline,
        has_words,
        in_fence,
        is_heading: is_heading(raw),
    });
}

pub(super) fn assign_sentences(
    reply: &ReplyText,
    sentences: &[SentenceSpan],
) -> Vec<Option<usize>> {
    reply
        .references
        .iter()
        .map(|placed| {
            let own_idx = sentences.iter().position(|span| {
                placed.range.start >= span.range.start && placed.range.end <= span.range.end
            })?;
            let own = sentences.get(own_idx)?;
            let prefix_before = reply.without_references_in(own.range.start..placed.range.start);
            if prefix_before.chars().any(char::is_alphanumeric) {
                return Some(own_idx);
            }
            // No words before `[sN]` inside its own split chunk: check if the
            // immediately preceding same-paragraph chunk ended at punctuation
            // with words (e.g. `"Alpha." [s1]`), provided that earlier chunk
            // doesn't already carry its own reference when this chunk continues
            // with words after `[sN]`.
            if let Some(prev_idx) = own_idx.checked_sub(1) {
                if let Some(prev) = sentences.get(prev_idx) {
                    let prev_has_ref = reply.references.iter().any(|other| {
                        other.range.start >= prev.range.start && other.range.end <= prev.range.end
                    });
                    let after_has_words = reply
                        .without_references_in(placed.range.end..own.range.end)
                        .chars()
                        .any(char::is_alphanumeric);
                    if !prev.ended_by_newline
                        && prev.has_words
                        && !(prev_has_ref && after_has_words)
                    {
                        return Some(prev_idx);
                    }
                }
            }
            Some(own_idx)
        })
        .collect()
}
