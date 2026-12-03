//! A quotation is settled without a model: the words are in the passage it
//! cites or they are not. The judge reads a made-up sentence beside a passage
//! about the same thing and can only hesitate, which shows the reader nothing,
//! so a cited quotation is looked for in the text itself.
//!
//! Only a quotation with a marker right behind it counts. One cited further
//! along its sentence is as often a document's title, which no passage holds.

use std::collections::{BTreeSet, HashSet};

use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::shared::text::same_text::{self, long_enough_quote, quotation};
use lattice_core::shared::text::{
    quotation_inner, quotation_spans, split_bracketed_edits, unwrap_case_edits,
};

use super::lexical::{passage_text, prose_lines, source_index, split_sentences, LexicalClaim};
use super::marked;
use crate::features::conversation::chat::reply_text::ReplyText;

const ELLIPSES: &[&str] = &["...", "\u{2026}"];

struct Quotation<'a> {
    text: &'a str,
    /// The markers behind it, and any right before it: some answers label a
    /// quotation first, so the marker behind it may be the next one's.
    cited: BTreeSet<u32>,
}

/// The claims that quote words the passages they cite do not hold.
pub(super) fn misquoted_claims(
    reply: &ReplyText,
    sources: &[SourceDto],
    claims: &[LexicalClaim],
) -> HashSet<usize> {
    let mut misquoted = HashSet::new();
    for line in prose_lines(&marked::marked(reply)) {
        for quoted in quotations(&line) {
            let Some(passages) = cited_passages(&quoted.cited, sources) else {
                continue;
            };
            for fragment in quoted_sentences(quoted.text) {
                if passages
                    .iter()
                    .any(|passage| quotation(passage, &fragment).is_some())
                {
                    continue;
                }
                misquoted.extend(claims.iter().enumerate().filter_map(|(index, claim)| {
                    let cites = claim
                        .citation_ids
                        .iter()
                        .any(|id| quoted.cited.contains(id));
                    let claim_text = unwrap_case_edits(&claim.claim_text);
                    (cites && same_text::find(&claim_text, &fragment).is_some()).then_some(index)
                }));
            }
        }
    }
    misquoted
}

/// Matching spans `(start, end)` in `source_text` for explicit quotations found
/// inside a cited prose slice `prose` (excluding misquoted fragments not held by
/// `source_text`).
pub(in crate::features::conversation::chat) fn matched_quotations(
    prose: &str,
    source_text: &str,
) -> Vec<(usize, usize)> {
    quotation_spans(prose)
        .into_iter()
        .filter_map(|span| quotation_inner(prose, span))
        .flat_map(quoted_sentences)
        .filter_map(|fragment| quotation(source_text, &fragment))
        .collect()
}

/// The cited quotations of one line. Claims are cut at a full stop even inside
/// a quotation, so these are read from the line, not from its sentences.
fn quotations(line: &str) -> Vec<Quotation<'_>> {
    quotation_spans(line)
        .into_iter()
        .filter_map(|span| {
            let text = quotation_inner(line, span.clone())?;
            let before = line.get(..span.start).unwrap_or_default();
            let after = line.get(span.end..).unwrap_or_default();
            let behind = markers_behind(after);
            (!behind.is_empty()).then(|| Quotation {
                text,
                cited: behind.union(&markers_before(before)).copied().collect(),
            })
        })
        .collect()
}

fn markers_behind(text: &str) -> BTreeSet<u32> {
    let mut rest = text
        .strip_prefix(['.', ',', ';', ':'])
        .unwrap_or(text)
        .trim_start();
    let mut cited = BTreeSet::new();
    while let Some((number, tail)) = marked::leading(rest) {
        cited.insert(number);
        rest = tail.trim_start();
    }
    cited
}

fn markers_before(text: &str) -> BTreeSet<u32> {
    let mut rest = text.trim_end();
    let mut cited = BTreeSet::new();
    while let Some((head, number)) = marked::trailing(rest) {
        cited.insert(number);
        rest = head.trim_end();
    }
    cited
}

/// Each cited passage's text, or None when one cannot be read: a quotation is
/// not missing from a page nobody has the text of.
fn cited_passages<'a>(cited: &BTreeSet<u32>, sources: &'a [SourceDto]) -> Option<Vec<&'a str>> {
    cited
        .iter()
        .map(|id| {
            let text = passage_text(sources.get(source_index(*id, sources)?)?);
            (!text.trim().is_empty()).then_some(text)
        })
        .collect()
}

/// What a quotation gives word for word, a sentence at a time, so that where
/// it runs over a sentence's end only the sentence that is wrong is marked.
fn quoted_sentences(text: &str) -> Vec<String> {
    let text = marked::without(text);
    let mut parts = vec![text.as_str()];
    for ellipsis in ELLIPSES {
        parts = parts
            .into_iter()
            .flat_map(|part| part.split(ellipsis))
            .collect();
    }
    parts
        .into_iter()
        .flat_map(split_bracketed_edits)
        .flat_map(split_sentences)
        .map(|sentence| unwrap_case_edits(sentence.trim()))
        .filter(|sentence| long_enough_quote(sentence))
        .collect()
}

#[cfg(test)]
mod tests;
