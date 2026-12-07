//! A lesson's text as far as its claims are verified, under the lesson's
//! verification policy: every sentence of an unverified or unsettled claim is
//! left out, and so is a section most of whose claims are ungrounded, unless
//! that would leave the lesson with no text.

use super::{UnverifiedClaim, UnverifiedPolicy};
use lattice_core::shared::text::same_text::{self, overlaps};
use lattice_core::shared::text::segmentation::{code_fences, sentences};
use lattice_core::shared::text::{contains_word, WordCase};

/// Whether the code a section holds stays in its verified text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CodeFences {
    /// Code blocks are left out: a quiz is written from prose.
    Strip,
    /// Code blocks stay, so a reader sees the section's code as written.
    Keep,
}

/// The verified text of each of `blocks`, a lesson's sections as (section
/// index, body), under `policy`; `code` says whether code blocks stay.
pub(crate) fn verified_bodies(
    policy: &UnverifiedPolicy,
    blocks: &[(usize, String)],
    code: CodeFences,
) -> Vec<String> {
    let by_block = policy.unverified_block_claims(blocks.len());
    let counts = policy.block_claim_counts(blocks.len());
    let strip = |ordinal: &usize, body: &str| {
        let claims = by_block.get(ordinal).map_or(&[][..], Vec::as_slice);
        strip_unverified_sentences(body, claims, code)
    };
    let filtered: Vec<String> = blocks
        .iter()
        .map(|(ordinal, body)| {
            let dominated = by_block.contains_key(ordinal)
                && counts
                    .get(ordinal)
                    .is_some_and(|block| block.is_ungrounded_dominated());
            if dominated {
                String::new()
            } else {
                strip(ordinal, body)
            }
        })
        .collect();
    if filtered.iter().any(|body| !body.trim().is_empty()) {
        return filtered;
    }
    blocks
        .iter()
        .map(|(ordinal, body)| strip(ordinal, body))
        .collect()
}

fn strip_unverified_sentences(body: &str, claims: &[UnverifiedClaim], code: CodeFences) -> String {
    let fences = match code {
        CodeFences::Strip => code_fences(body),
        CodeFences::Keep => Vec::new(),
    };
    if (claims.is_empty() && fences.is_empty()) || body.trim().is_empty() {
        return body.to_owned();
    }
    let sentence_spans = sentences(body);
    if sentence_spans.is_empty() {
        if !fences.is_empty() {
            return String::new();
        }
        let covered = claims
            .iter()
            .any(|c| c.span.is_some() || quote_matches_sentence(body, &c.quote));
        return if covered {
            String::new()
        } else {
            body.to_owned()
        };
    }

    let mut out = String::new();
    let mut prev_end: Option<usize> = None;
    let mut skipped_since_kept = false;
    for (start, end) in sentence_spans {
        let Some(text) = body.get(start..end) else {
            continue;
        };
        let trimmed = text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let in_fence = fences
            .iter()
            .any(|fence| overlaps((start, end), (fence.whole().start, fence.whole().end)));
        let blocked = in_fence
            || claims.iter().any(|claim| {
                let span = claim
                    .span
                    .and_then(|s| valid_claim_span(body, s, &claim.quote));
                span.is_some_and(|s| overlaps((start, end), s))
                    || quote_matches_sentence(trimmed, &claim.quote)
            });
        if blocked {
            skipped_since_kept = true;
            continue;
        }
        if let Some(last_end) = prev_end {
            let fence_between = fences
                .iter()
                .any(|fence| overlaps((last_end, start), (fence.whole().start, fence.whole().end)));
            if skipped_since_kept || fence_between {
                out.push_str("\n\n\n");
            } else if let Some(between) = body.get(last_end..start) {
                out.push_str(between);
            } else {
                out.push(' ');
            }
        }
        out.push_str(text);
        prev_end = Some(end);
        skipped_since_kept = false;
    }
    out
}

fn valid_claim_span(body: &str, span: (usize, usize), quote: &str) -> Option<(usize, usize)> {
    let (cs, ce) = span;
    if cs >= ce || ce > body.len() || !body.is_char_boundary(cs) || !body.is_char_boundary(ce) {
        return None;
    }
    let slice = body.get(cs..ce)?;
    quote_matches_sentence(slice, quote).then_some(span)
}

/// `text` and `quote` trimmed and folded, when neither folds to nothing.
fn folded(text: &str, quote: &str) -> Option<(String, String)> {
    let (text, quote) = (same_text::fold(text.trim()), same_text::fold(quote.trim()));
    (!text.is_empty() && !quote.is_empty()).then_some((text, quote))
}

/// Whether `text` and `quote` are, folded, the same words, or one holds the
/// other and is long enough to be a quotation.
pub(crate) fn quotes_alike(text: &str, quote: &str) -> bool {
    let (text, quote) = (text.trim(), quote.trim());
    folded(text, quote).is_some_and(|(folded_text, folded_quote)| {
        folded_text == folded_quote
            || (quote.chars().count() >= same_text::MIN_QUOTE_CHARS
                && same_text::find(text, quote).is_some())
            || (text.chars().count() >= same_text::MIN_QUOTE_CHARS
                && same_text::find(quote, text).is_some())
    })
}

/// Whether the sentence `text` is the one a claim quoting `quote` is on: the
/// two are alike, or the sentence holds a quote too short to be a quotation as
/// a whole word.
fn quote_matches_sentence(text: &str, quote: &str) -> bool {
    quotes_alike(text, quote)
        || folded(text, quote)
            .is_some_and(|(text, quote)| contains_word(&text, &quote, WordCase::Sensitive))
}
