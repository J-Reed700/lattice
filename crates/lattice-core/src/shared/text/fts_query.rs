//! The strict half of turning free text into an FTS5 `MATCH` expression,
//! shared by every lexical reader of the chunk indexes.
//!
//! Two rules matter more than the rest:
//!
//! * **Every term is emitted as a quoted FTS5 string.** A bareword is only
//!   legal for some inputs (FTS5 rejects one that starts with a digit) and it
//!   puts user text where `NEAR`, `*`, `:`, `-`, `AND`/`OR`/`NOT` and
//!   parentheses are operators. Quoting with `"` doubled is the one form that
//!   is always a literal.
//! * **A term is kept for having any alphanumeric character, in any script.**
//!   The previous rule required an ASCII letter, which silently emptied the
//!   lexical branch for Cyrillic, Greek, Japanese and Chinese queries, and for
//!   anything numeric: `4012`, `429`, `2026`.

use super::salience::term_salience;
use super::{alphanumeric_terms, is_stopword, normalize_typographic_text};
use rust_stemmers::{Algorithm, Stemmer};
use std::collections::HashSet;
use std::sync::LazyLock;

/// Minimum length, in characters, of a term written in a script that separates
/// words with spaces. Short English words carry almost no retrieval signal and
/// the porter tokenizer indexes a great many of them.
const MIN_TERM_CHARS: usize = 3;

/// Cap on the terms in one `MATCH` expression, including stems, so that
/// pathological multi-thousand-word prompts cannot stall FTS5 planning.
const MAX_TERMS: usize = 16;

/// The trigram tokenizer emits no token for a shorter string, so a shorter term
/// cannot use the trigram index and would only widen the query for nothing.
const TRIGRAM_MIN_CHARS: usize = 3;

/// `bm25()` weight of a chunk's `header` column (its context prefix) relative
/// to `content` at 1.0, in both chunk indexes and for every lexical reader.
///
/// FTS5 adds column-weighted term counts and normalises by the whole row, so
/// 1.0 ranks exactly as prefix and body concatenated in one column did. On the
/// v3 fixture a title or heading word was worth more than that: 2.0 raised the
/// keyword branch alone from nDCG@5 0.673 to 0.684 (paired 95% CI +0.001 to
/// +0.022), with recall flat from 1.5 to 6, while the fused hybrid ranking did
/// not move. Weight 0, the header ignored, cost the keyword branch 3.8 points
/// of recall. See `evals/retrieval/2026-10-12-RERANKER-FTS-HEADER-FUSION.md`.
pub const HEADER_BM25_WEIGHT: f64 = 2.0;

/// Which chunk index a normalized query has to run against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FtsIndex {
    /// `chunks_fts`, tokenized `porter unicode61 remove_diacritics 2`.
    Words,
    /// `chunks_trigram`, tokenized `trigram`.
    ///
    /// `unicode61` does not segment CJK: it indexes an unbroken run of Han or
    /// Kana as a single token, so a query for two characters of a ten-character
    /// run matches nothing at all. Overlapping three-character windows are the
    /// standard FTS5 answer, and they are only worth their index size for the
    /// queries that need them.
    Trigram,
}

impl FtsIndex {
    /// The virtual table this index lives in.
    pub fn table(self) -> &'static str {
        match self {
            FtsIndex::Words => "chunks_fts",
            FtsIndex::Trigram => "chunks_trigram",
        }
    }
}

/// A `MATCH` expression and the index it addresses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FtsQuery {
    pub index: FtsIndex,
    pub match_expression: String,
}

/// An FTS5 query made only of quoted terms, or `None` when the input has no
/// searchable term. It never passes input through, so it cannot reproduce a
/// syntax error raised by the caller's own operators.
pub fn strict_tokenize(query: &str) -> Option<FtsQuery> {
    let normalized = normalize_typographic_text(query);
    let query = normalized.as_ref();
    let index = if contains_cjk(query) {
        FtsIndex::Trigram
    } else {
        FtsIndex::Words
    };

    let terms = selected_terms(query, index);
    if terms.is_empty() {
        return None;
    }

    let match_expression = terms
        .iter()
        .map(|term| quote(term))
        .collect::<Vec<_>>()
        .join(" OR ");
    Some(FtsQuery {
        index,
        match_expression,
    })
}

/// An FTS5 string literal: the one form no user input can escape from.
fn quote(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

/// Han, Kana, Hangul and the CJK extensions: the scripts `unicode61` runs
/// together into one token because they are written without spaces.
fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x3040..=0x30FF     // Hiragana, Katakana
        | 0x31F0..=0x31FF   // Katakana phonetic extensions
        | 0x3400..=0x4DBF   // CJK unified ideographs extension A
        | 0x4E00..=0x9FFF   // CJK unified ideographs
        | 0xF900..=0xFAFF   // CJK compatibility ideographs
        | 0xAC00..=0xD7AF   // Hangul syllables
        | 0x20000..=0x2FA1F // CJK unified ideographs extensions B onwards
    )
}

/// Whether any character belongs to a script that needs the trigram index.
pub fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk)
}

/// Whether a token is worth putting in the query.
///
/// The English minimum length is a property of English, not of text: two Han
/// characters are a word, and a bare number is often the most selective thing
/// in the query (`ERR-4012`, `429`, the year in "before the 2026 change").
fn keep_term(term: &str, index: FtsIndex) -> bool {
    if !term.chars().any(char::is_alphanumeric) {
        return false;
    }
    let length = term.chars().count();
    if index == FtsIndex::Trigram {
        return length >= TRIGRAM_MIN_CHARS;
    }
    if contains_cjk(term) || term.chars().any(char::is_numeric) {
        return length >= 1;
    }
    length >= MIN_TERM_CHARS
}

/// The porter stemmer only knows English, so it is only applied to a term that
/// could be an English word. Running it over transliterated or accented input
/// invents terms that are in no index.
fn stem_term(term: &str) -> Option<String> {
    if !term.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    // global-state: immutable read-only stemmer instance initialized once for query normalization
    static EN_STEMMER: LazyLock<Stemmer> = LazyLock::new(|| Stemmer::create(Algorithm::English));
    Some(EN_STEMMER.stem(term).to_string())
}

/// A term carrying a number of at least two characters: `2026`, `429`, `4012`,
/// `v2`.
///
/// These are exempt from the relative-salience cut below. Character entropy is
/// a proxy for how informative a *word* is, and a poor one for a number:
/// `2026` scores 1.82 where `workspace` scores 4.62, so in "before the 2026
/// change, how long were daily workspace recovery points retained?" the cut
/// removed the one term that tells the superseded policy from the current one.
/// A single stray digit is still left to the cut, where it scores zero.
fn carries_a_number(term: &str) -> bool {
    term.chars().any(char::is_numeric) && term.chars().count() >= 2
}

/// Extract exact FTS5 adjacency phrases for compound alphanumeric identifiers
/// such as `TCK-4246`, `ERR-4012`, `PO-14767`, or `ViT-H/14`.
///
/// FTS5 splits `-` and `/` into adjacent tokens, so an unphrased OR query
/// matches every document containing the prefix (`TCK`) or digits separately.
/// Emitting the quoted phrase `"tck 4246"` gives the unique matching document
/// maximal BM25 IDF while keeping the individual numeric token for OCR fallback.
fn compound_identifier_phrases(query: &str) -> Vec<String> {
    let mut phrases = Vec::new();
    let mut seen = HashSet::new();
    for raw in query.split_whitespace() {
        let trimmed = raw.trim_matches(|c: char| !c.is_alphanumeric());
        if !trimmed.contains(['-', '/']) {
            continue;
        }
        let segments: Vec<String> = trimmed
            .split(['-', '/'])
            .filter(|seg| !seg.is_empty() && seg.chars().all(char::is_alphanumeric))
            .map(str::to_lowercase)
            .collect();
        if segments.len() < 2 {
            continue;
        }
        let has_alpha = segments
            .iter()
            .any(|seg| seg.chars().any(char::is_alphabetic));
        let has_digit = segments.iter().any(|seg| seg.chars().any(char::is_numeric));
        if has_alpha && has_digit {
            let phrase = segments.join(" ");
            if seen.insert(phrase.clone()) {
                phrases.push(phrase);
            }
        }
    }
    phrases
}

/// Rank the query's terms by salience and keep the band near the best one.
///
/// Closed-class English function words (`which`, `when`, `that`, `from`, …) are
/// filtered with [`is_stopword`] whenever content terms exist so they neither
/// dilute BM25 scoring nor raise the relative salience cutoff above short
/// high-signal identifiers.
fn select_informative_terms(terms: Vec<String>, max_terms: usize, index: FtsIndex) -> Vec<String> {
    let mut deduped = Vec::new();
    let mut seen = HashSet::new();
    for term in terms {
        if keep_term(&term, index) && seen.insert(term.clone()) {
            deduped.push(term);
        }
    }
    if deduped.is_empty() {
        return Vec::new();
    }

    let content_only: Vec<String> = deduped
        .iter()
        .filter(|term| carries_a_number(term) || !is_stopword(term))
        .cloned()
        .collect();
    let candidates = if content_only.is_empty() {
        deduped
    } else {
        content_only
    };

    let mut ranked: Vec<(String, f32)> = candidates
        .into_iter()
        .map(|term| {
            let score = term_salience(&term);
            (term, score)
        })
        .collect();
    ranked.sort_by(|a, b| {
        b.1.partial_cmp(&a.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.0.cmp(&b.0))
    });

    let best_score = ranked.first().map(|(_, score)| *score).unwrap_or(0.0);
    if best_score <= f32::EPSILON {
        return ranked
            .into_iter()
            .take(max_terms)
            .map(|(term, _)| term)
            .collect();
    }

    let mut selected: Vec<String> = ranked
        .iter()
        .filter_map(|(term, score)| {
            (carries_a_number(term) || *score >= best_score * 0.42).then_some(term.clone())
        })
        .take(max_terms)
        .collect();
    if selected.is_empty() {
        selected = ranked
            .into_iter()
            .take(max_terms.min(3))
            .map(|(term, _)| term)
            .collect();
    }
    selected
}

fn selected_terms(query: &str, index: FtsIndex) -> Vec<String> {
    let mut seen = HashSet::new();
    let deduped: Vec<String> = alphanumeric_terms(query)
        .into_iter()
        .filter(|term| !term.is_empty() && seen.insert(term.clone()))
        .collect();

    let mut phrases = if index == FtsIndex::Words {
        compound_identifier_phrases(query)
    } else {
        Vec::new()
    };
    // Reserve at least half of `MAX_TERMS` for regular content terms/stems
    // even if a query lists many hyphenated identifiers.
    phrases.truncate(MAX_TERMS / 2);
    let budget = MAX_TERMS.saturating_sub(phrases.len());
    let mut selected = phrases;
    selected.extend(select_informative_terms(deduped, budget, index));
    if selected.is_empty() || index == FtsIndex::Trigram {
        // Trigram matching is on raw character windows; an English stem is not
        // a substring of the inflected form often enough to be worth a term.
        return selected;
    }

    let mut seen: HashSet<String> = selected.iter().cloned().collect();
    for term in selected.clone() {
        if selected.len() >= MAX_TERMS {
            break;
        }
        let Some(stem) = stem_term(&term) else {
            continue;
        };
        if stem != term && stem.chars().count() >= MIN_TERM_CHARS && seen.insert(stem.clone()) {
            selected.push(stem);
        }
    }
    selected
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared::text::salience::term_entropy;

    fn terms_of(query: &str) -> Vec<String> {
        let built = strict_tokenize(query).expect("query produced no terms");
        built
            .match_expression
            .split(" OR ")
            .map(|term| term.trim_matches('"').to_string())
            .collect()
    }

    /// The point of quoting: no input can leave the literal and become syntax.
    #[test]
    fn fts5_operators_in_the_input_stay_inside_the_literal() {
        let hostile = "alpha NEAR(beta gamma) col:value -minus (paren) bravo* AND NOT charlie";
        let built = strict_tokenize(hostile).expect("terms");
        for part in built.match_expression.split(" OR ") {
            let inner = part
                .strip_prefix('"')
                .and_then(|p| p.strip_suffix('"'))
                .unwrap_or_else(|| panic!("unquoted term {part}"));
            assert!(
                inner.chars().all(char::is_alphanumeric),
                "term {inner:?} carries syntax"
            );
        }
    }

    #[test]
    fn an_embedded_quote_is_doubled_rather_than_closing_the_literal() {
        assert_eq!(quote("say\"hi"), "\"say\"\"hi\"");
    }

    /// Entropy over characters, not bytes: two terms with the same character
    /// makeup must score the same whatever their encoding costs.
    #[test]
    fn entropy_does_not_punish_multibyte_terms() {
        assert!((term_entropy("abcd") - term_entropy("абвг")).abs() < 1e-5);
        assert!((term_entropy("abcd") - 2.0).abs() < 1e-5);
    }

    #[test]
    fn many_compound_identifiers_never_exceed_max_terms() {
        let many: String = (0..25)
            .map(|i| format!("ERR-{i:04}"))
            .collect::<Vec<_>>()
            .join(" ");
        let terms = terms_of(&format!("{many} retention"));
        assert!(
            terms.len() <= MAX_TERMS,
            "got {} terms: {terms:?}",
            terms.len()
        );
        assert!(terms.contains(&"retention".to_string()), "{terms:?}");
    }
}
