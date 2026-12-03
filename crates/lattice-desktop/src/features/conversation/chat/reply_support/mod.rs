//! Per-chip citation support metadata and unquoted quotation wrapping for
//! chat, Explorer, and journal-insight replies (§4, §7.2).

mod sentences;
mod unquoted;

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;
use std::ops::Range;

use lattice_core::application::contracts::replies::{
    ByteSpanDto, QuoteDto, Relation, ReplyPieceDto, SupportDto,
};
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::services::claim_verification::ClaimVerdict;
use lattice_core::application::services::model_contract::shown::Kind;
use lattice_core::application::services::tool_handles::Source;
use lattice_core::shared::markdown_math::inline_math_spans;
use lattice_core::shared::text::segmentation::{code_fences, CodeFence};
use lattice_core::shared::text::{quotation_spans, same_text};
use serde_json::Value;

use self::sentences::{assign_sentences, split_sentence_spans, SentenceSpan};
use self::unquoted::find_unquoted_in_sentence;
use super::reply_text::{wire, Placed, ReplyText};
use super::verification::{lexical, quotes, StoredClaimVerdict, VerificationMethod};

#[derive(Debug, Clone)]
struct IndexedVerdict {
    stored: StoredClaimVerdict,
    folded: String,
}

#[derive(Debug, Clone)]
struct ReferenceSupport {
    support: Option<SupportDto>,
    quoted_span: Option<Range<usize>>,
}

struct ReplyLayout<'a> {
    reply: &'a ReplyText,
    fences: Vec<CodeFence>,
    formulas: Vec<Range<usize>>,
}

impl<'a> ReplyLayout<'a> {
    fn of(reply: &'a ReplyText) -> Self {
        Self {
            reply,
            fences: code_fences(&reply.text),
            formulas: inline_math_spans(&reply.text),
        }
    }
}

struct SourceText<'a> {
    /// Full page text stored on a captured snapshot (starts at byte 0).
    full: Option<&'a str>,
    /// Passage text (content or excerpt) without document byte offset.
    passage: &'a str,
}

impl<'a> SourceText<'a> {
    fn of(source: &'a SourceDto) -> Self {
        let full = source
            .web_snapshot
            .as_ref()
            .map(|snapshot| snapshot.text.as_str())
            .filter(|text| !text.trim().is_empty());
        let passage = lexical::passage_text(source);
        Self { full, passage }
    }

    fn haystack(&self) -> &'a str {
        self.full.unwrap_or(self.passage)
    }

    /// Locates `quote` in `web_snapshot.text` (returning a document byte span)
    /// or `passage` (`span: None` because chunk byte offsets are unknown).
    fn anchor_for_find(
        &self,
        quote: &str,
        matched: fn(&str, &str) -> Option<(usize, usize)>,
    ) -> Option<QuoteDto> {
        if let Some(full) = self.full {
            if let Some((start, end)) = matched(full, quote) {
                if let Some(exact) = full.get(start..end) {
                    return Some(QuoteDto {
                        exact: exact.to_owned(),
                        span: Some(ByteSpanDto { start, end }),
                    });
                }
            }
        }
        if let Some((start, end)) = matched(self.passage, quote) {
            if let Some(exact) = self.passage.get(start..end) {
                return Some(QuoteDto {
                    exact: exact.to_owned(),
                    span: None,
                });
            }
        }
        None
    }

    /// Locates `quote` inside `web_snapshot.text` if available, else returns an
    /// unspanned anchor carrying `quote`.
    fn anchor_from_evidence(&self, quote: &str) -> QuoteDto {
        self.anchor_for_find(quote, same_text::find)
            .unwrap_or_else(|| QuoteDto {
                exact: quote.to_owned(),
                span: None,
            })
    }
}

/// Converts `reply` into frontend pieces with `ReplyReferenceDto.support`
/// populated from `verification` and `sources`, and exact unquoted quotations
/// wrapped as `ReplyPieceDto::Quoted` (§4, §7.2).
pub(crate) fn pieces(
    reply: &ReplyText,
    sources: &[SourceDto],
    verification: Option<&Value>,
) -> Vec<ReplyPieceDto> {
    if reply.references.is_empty() {
        return reply.pieces();
    }

    let verdicts = parse_verdicts(verification);
    let layout = ReplyLayout::of(reply);
    let sentences = split_sentence_spans(reply, &layout.fences, &layout.formulas);
    let ref_sentences = assign_sentences(reply, &sentences);

    let mut per_ref: Vec<ReferenceSupport> = Vec::with_capacity(reply.references.len());
    let mut kept_quotes: Vec<Range<usize>> = Vec::new();

    for (ref_index, placed) in reply.references.iter().enumerate() {
        let sentence = ref_sentences
            .get(ref_index)
            .and_then(|&idx| idx.and_then(|i| sentences.get(i)));
        let outcome = evaluate_reference(&layout, placed, sentence, sources, &verdicts);
        if let Some(span) = outcome.quoted_span.clone() {
            if can_keep_quoted_span(reply, &kept_quotes, &span) {
                kept_quotes.push(span);
            }
        }
        per_ref.push(outcome);
    }

    assemble_pieces(reply, &per_ref, &kept_quotes)
}

fn cites_support() -> ReferenceSupport {
    ReferenceSupport {
        support: Some(SupportDto {
            relation: Relation::Cites,
            anchors: Vec::new(),
        }),
        quoted_span: None,
    }
}

fn ineligible_support<'v, 's>(
    reply: &ReplyText,
    placed: &Placed,
    sentence: Option<&'s SentenceSpan>,
    verdicts: &'v [IndexedVerdict],
) -> Result<(&'v IndexedVerdict, &'s SentenceSpan, String), ReferenceSupport> {
    if placed.reference.prefix != Source::PREFIX {
        return Err(ReferenceSupport {
            support: None,
            quoted_span: None,
        });
    }
    let Some(sentence) = sentence else {
        return Err(cites_support());
    };
    if sentence.in_fence || sentence.is_heading {
        return Err(cites_support());
    }
    let sentence_plain = reply.without_references_in(sentence.range.clone());
    let Some(verdict) = find_matching_verdict(&sentence_plain, placed.reference.number, verdicts)
    else {
        return Err(cites_support());
    };
    if verdict.stored.verdict != ClaimVerdict::Supported {
        return Err(cites_support());
    }
    Ok((verdict, sentence, sentence_plain))
}

fn explicit_quote_support(
    reply: &ReplyText,
    sentence: &SentenceSpan,
    placed: &Placed,
    text: &SourceText<'_>,
    haystack: &str,
) -> Option<ReferenceSupport> {
    let prose = explicit_quote_context(reply, sentence, placed);
    let spans = quotes::matched_quotations(&prose, haystack);
    if spans.is_empty() {
        return None;
    }
    let anchors = spans
        .into_iter()
        .filter_map(|(start, end)| {
            let exact = haystack.get(start..end)?;
            text.anchor_for_find(exact, same_text::quotation)
                .or_else(|| {
                    Some(QuoteDto {
                        exact: exact.to_owned(),
                        span: None,
                    })
                })
        })
        .collect();
    Some(ReferenceSupport {
        support: Some(SupportDto {
            relation: Relation::Quotes,
            anchors,
        }),
        quoted_span: None,
    })
}

fn unquoted_quote_support(
    layout: &ReplyLayout<'_>,
    sentence: &SentenceSpan,
    placed: &Placed,
    text: &SourceText<'_>,
    haystack: &str,
) -> Option<ReferenceSupport> {
    let (prose_span, exact_quote) = find_unquoted_in_sentence(
        layout.reply,
        sentence,
        placed,
        &layout.fences,
        &layout.formulas,
        haystack,
    )?;
    let anchor = text
        .anchor_for_find(&exact_quote, same_text::quotation)
        .unwrap_or(QuoteDto {
            exact: exact_quote,
            span: None,
        });
    Some(ReferenceSupport {
        support: Some(SupportDto {
            relation: Relation::Quotes,
            anchors: vec![anchor],
        }),
        quoted_span: Some(prose_span),
    })
}

fn verbatim_or_quote_method_support(
    verdict: &StoredClaimVerdict,
    sentence_plain: &str,
    source: &SourceDto,
    text: &SourceText<'_>,
    haystack: &str,
) -> Option<ReferenceSupport> {
    let is_verbatim = verdict.method == VerificationMethod::Quote
        || (verdict.method == VerificationMethod::Lexical
            && lexical::is_verbatim_copy(sentence_plain, source));
    if !is_verbatim {
        return None;
    }
    let candidate = verdict
        .evidence_quote
        .as_deref()
        .map(str::trim)
        .filter(|quote| !quote.is_empty())
        .map(str::to_owned)
        .or_else(|| lexical::best_sentence(sentence_plain, haystack));
    let anchors = candidate
        .map(|quote| vec![text.anchor_from_evidence(&quote)])
        .unwrap_or_default();
    Some(ReferenceSupport {
        support: Some(SupportDto {
            relation: Relation::Quotes,
            anchors,
        }),
        quoted_span: None,
    })
}

fn evaluate_reference(
    layout: &ReplyLayout<'_>,
    placed: &Placed,
    sentence: Option<&SentenceSpan>,
    sources: &[SourceDto],
    verdicts: &[IndexedVerdict],
) -> ReferenceSupport {
    let (verdict, sentence, sentence_plain) =
        match ineligible_support(layout.reply, placed, sentence, verdicts) {
            Ok(tuple) => tuple,
            Err(early) => return early,
        };

    let Some(source) =
        lexical::source_index(placed.reference.number, sources).and_then(|idx| sources.get(idx))
    else {
        return ReferenceSupport {
            support: Some(SupportDto {
                relation: Relation::Backs,
                anchors: backs_anchors_without_source(&verdict.stored),
            }),
            quoted_span: None,
        };
    };

    let text = SourceText::of(source);
    let haystack = text.haystack();
    if haystack.trim().is_empty() {
        let relation = if verdict.stored.method == VerificationMethod::Quote {
            Relation::Quotes
        } else {
            Relation::Backs
        };
        return ReferenceSupport {
            support: Some(SupportDto {
                relation,
                anchors: backs_anchors_without_source(&verdict.stored),
            }),
            quoted_span: None,
        };
    }

    explicit_quote_support(layout.reply, sentence, placed, &text, haystack)
        .or_else(|| unquoted_quote_support(layout, sentence, placed, &text, haystack))
        .or_else(|| {
            verbatim_or_quote_method_support(
                &verdict.stored,
                &sentence_plain,
                source,
                &text,
                haystack,
            )
        })
        .unwrap_or_else(|| ReferenceSupport {
            support: Some(SupportDto {
                relation: Relation::Backs,
                anchors: backs_anchors_for_source(&verdict.stored, &text),
            }),
            quoted_span: None,
        })
}

fn backs_anchors_without_source(verdict: &StoredClaimVerdict) -> Vec<QuoteDto> {
    verdict
        .evidence_quote
        .as_deref()
        .map(str::trim)
        .filter(|quote| !quote.is_empty())
        .map(|quote| QuoteDto {
            exact: quote.to_owned(),
            span: None,
        })
        .into_iter()
        .collect()
}

fn backs_anchors_for_source(verdict: &StoredClaimVerdict, text: &SourceText<'_>) -> Vec<QuoteDto> {
    let Some(quote) = verdict
        .evidence_quote
        .as_deref()
        .map(str::trim)
        .filter(|quote| !quote.is_empty())
    else {
        return Vec::new();
    };
    if let Some(anchor) = text.anchor_for_find(quote, same_text::find) {
        return vec![anchor];
    }
    if verdict.citation_ids.len() <= 1 || text.haystack().trim().is_empty() {
        return vec![QuoteDto {
            exact: quote.to_owned(),
            span: None,
        }];
    }
    Vec::new()
}

fn explicit_quote_context(reply: &ReplyText, sentence: &SentenceSpan, placed: &Placed) -> String {
    let line_start = reply
        .text
        .get(..sentence.range.start)
        .and_then(|head| head.rfind('\n'))
        .map_or(0, |at| at + 1);
    let prev_ref_end = reply
        .references
        .iter()
        .filter(|other| other.range.end <= placed.range.start && other.range.end >= line_start)
        .map(|other| other.range.end)
        .max()
        .unwrap_or(line_start);
    let end = placed
        .range
        .start
        .max(sentence.range.end.min(placed.range.end));
    let to = end.min(reply.text.len());
    let line_end = reply
        .text
        .get(to..)
        .and_then(|tail| tail.find('\n'))
        .map_or(reply.text.len(), |at| to + at);
    let line = reply.text.get(line_start..line_end).unwrap_or_default();
    let rel_sent_start = sentence.range.start.saturating_sub(line_start);
    let opens_earlier = quotation_spans(line)
        .into_iter()
        .any(|span| span.start < rel_sent_start && rel_sent_start < span.end);
    let from = if opens_earlier {
        prev_ref_end.min(sentence.range.start)
    } else {
        sentence.range.start
    };
    reply.without_references_in(from..to)
}

fn ranges_overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

fn can_keep_quoted_span(
    reply: &ReplyText,
    existing: &[Range<usize>],
    candidate: &Range<usize>,
) -> bool {
    if candidate.start >= candidate.end {
        return false;
    }
    let overlaps_existing = existing.iter().any(|kept| ranges_overlap(candidate, kept));
    let crosses_reference = reply
        .references
        .iter()
        .any(|placed| ranges_overlap(candidate, &placed.range));
    !overlaps_existing && !crosses_reference
}

fn assemble_pieces(
    reply: &ReplyText,
    per_ref: &[ReferenceSupport],
    quoted_spans: &[Range<usize>],
) -> Vec<ReplyPieceDto> {
    let mut text_cuts: BTreeSet<usize> = BTreeSet::new();
    for span in quoted_spans {
        text_cuts.insert(span.start);
        text_cuts.insert(span.end);
    }

    let mut pieces = Vec::new();
    let mut at = 0usize;
    for (index, placed) in reply.references.iter().enumerate() {
        push_segmented_text(
            &mut pieces,
            &reply.text,
            at..placed.range.start,
            quoted_spans,
            &text_cuts,
        );
        let mut reference = wire(&placed.reference);
        reference.support = per_ref.get(index).and_then(|entry| entry.support.clone());
        pieces.push(ReplyPieceDto::Reference { reference });
        at = placed.range.end;
    }
    push_segmented_text(
        &mut pieces,
        &reply.text,
        at..reply.text.len(),
        quoted_spans,
        &text_cuts,
    );
    pieces
}

fn push_segmented_text(
    pieces: &mut Vec<ReplyPieceDto>,
    full_text: &str,
    range: Range<usize>,
    quoted_spans: &[Range<usize>],
    text_cuts: &BTreeSet<usize>,
) {
    if range.start >= range.end {
        return;
    }
    let mut from = range.start;
    for &cut in text_cuts.range((range.start + 1)..range.end) {
        push_chunk(pieces, full_text, from..cut, quoted_spans);
        from = cut;
    }
    push_chunk(pieces, full_text, from..range.end, quoted_spans);
}

fn push_chunk(
    pieces: &mut Vec<ReplyPieceDto>,
    full_text: &str,
    range: Range<usize>,
    quoted_spans: &[Range<usize>],
) {
    let Some(chunk) = full_text.get(range.clone()).filter(|s| !s.is_empty()) else {
        return;
    };
    let is_quoted = quoted_spans
        .iter()
        .any(|span| span.start <= range.start && range.end <= span.end);
    if is_quoted {
        pieces.push(ReplyPieceDto::Quoted {
            text: chunk.to_owned(),
        });
    } else {
        pieces.push(ReplyPieceDto::Text {
            text: chunk.to_owned(),
        });
    }
}

fn parse_verdicts(verification: Option<&Value>) -> Vec<IndexedVerdict> {
    let Some(items) = verification
        .and_then(|v| v.get("claimVerdicts"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let mut stored: StoredClaimVerdict = serde_json::from_value(item.clone()).ok()?;
            stored.sentence = stored.sentence.trim().to_owned();
            let folded = same_text::fold(&stored.sentence);
            Some(IndexedVerdict { stored, folded })
        })
        .collect()
}

fn find_matching_verdict<'a>(
    sentence_plain: &str,
    citation_number: u32,
    verdicts: &'a [IndexedVerdict],
) -> Option<&'a IndexedVerdict> {
    let folded_sentence = same_text::fold(sentence_plain);
    let folded_trimmed = same_text::fold(sentence_plain.trim_end_matches('.'));
    let mut best: Option<(u8, usize, &'a IndexedVerdict)> = None;

    for verdict in verdicts {
        if !verdict.stored.citation_ids.is_empty()
            && !verdict.stored.citation_ids.contains(&citation_number)
        {
            continue;
        }
        let verdict_trimmed = same_text::fold(verdict.stored.sentence.trim_end_matches('.'));
        let tier = if !folded_sentence.is_empty() && verdict.folded == folded_sentence {
            3u8
        } else if !folded_trimmed.is_empty() && verdict_trimmed == folded_trimmed {
            2u8
        } else if same_text::overlap(&verdict.stored.sentence, sentence_plain) {
            1u8
        } else {
            continue;
        };
        let prefix_score = same_text::common_prefix(&verdict.folded, &folded_sentence);
        let replaces = best.is_none_or(|(best_tier, best_score, _)| {
            tier > best_tier || (tier == best_tier && prefix_score > best_score)
        });
        if replaces {
            best = Some((tier, prefix_score, verdict));
        }
    }
    best.map(|(_, _, verdict)| verdict)
}
