//! Strict FTS5 query tokenization for the hub's SQL-scoped lexical search.
//!
//! Mirrors the safety and multi-script rules of `features::search::engine::fts_query::strict_tokenize`
//! without introducing a cross-feature dependency edge in `feature-graph.txt`:
//! every term is emitted as a quoted FTS5 literal, numeric and non-Latin terms
//! survive, compound alphanumeric identifiers emit adjacency phrases, and CJK
//! queries route to `chunks_trigram`.

use lattice_core::shared::text::{is_stopword, normalize_typographic_text};
use once_cell::sync::Lazy;
use rust_stemmers::{Algorithm, Stemmer};
use std::collections::{HashMap, HashSet};

const MIN_TERM_CHARS: usize = 3;
const TRIGRAM_MIN_CHARS: usize = 3;
// Bounds the number of FTS5 terms per query (mirrors desktop search's query budget
// so pathological multi-thousand-word prompts cannot stall FTS5 planning).
const MAX_TERMS: usize = 16;

/// `bm25()` weight on the `header` column relative to `content` at 1.0.
pub const HEADER_BM25_WEIGHT: f64 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubFtsIndex {
    Words,
    Trigram,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HubFtsQuery {
    pub index: HubFtsIndex,
    pub match_expression: String,
}

pub fn strict_tokenize(query: &str) -> Option<HubFtsQuery> {
    let normalized = normalize_typographic_text(query);
    let text = normalized.as_ref();
    let index = if contains_cjk(text) {
        HubFtsIndex::Trigram
    } else {
        HubFtsIndex::Words
    };
    let terms = selected_terms(text, index);
    if terms.is_empty() {
        return None;
    }
    let match_expression = terms
        .iter()
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" OR ");
    Some(HubFtsQuery {
        index,
        match_expression,
    })
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xAC00..=0xD7AF
            | 0x20000..=0x2FA1F
    )
}

fn contains_cjk(text: &str) -> bool {
    text.chars().any(is_cjk)
}

fn tokenize(query: &str) -> Vec<String> {
    let mut terms = Vec::new();
    let mut current = String::new();
    for ch in query.chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                current.push(lower);
            }
        } else if !current.is_empty() {
            terms.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        terms.push(current);
    }
    terms
}

fn keep_term(term: &str, index: HubFtsIndex) -> bool {
    if !term.chars().any(char::is_alphanumeric) {
        return false;
    }
    let length = term.chars().count();
    if index == HubFtsIndex::Trigram {
        return length >= TRIGRAM_MIN_CHARS;
    }
    if contains_cjk(term) || term.chars().any(char::is_numeric) {
        return length >= 1;
    }
    length >= MIN_TERM_CHARS
}

fn carries_a_number(term: &str) -> bool {
    term.chars().any(char::is_numeric) && term.chars().count() >= 2
}

fn stem_term(term: &str) -> Option<String> {
    if !term.chars().all(|ch| ch.is_ascii_alphabetic()) {
        return None;
    }
    // global-state: immutable read-only stemmer instance initialized once for query normalization
    static EN_STEMMER: Lazy<Stemmer> = Lazy::new(|| Stemmer::create(Algorithm::English));
    Some(EN_STEMMER.stem(term).to_string())
}

fn term_entropy(term: &str) -> f32 {
    let length = term.chars().count();
    if length == 0 {
        return 0.0;
    }
    let mut counts: HashMap<char, usize> = HashMap::new();
    for ch in term.chars() {
        *counts.entry(ch).or_insert(0) += 1;
    }
    let denom = length as f32;
    counts.values().fold(0.0_f32, |acc, count| {
        let p = (*count as f32) / denom;
        if p <= f32::EPSILON {
            acc
        } else {
            acc - p * p.log2()
        }
    })
}

fn term_salience(term: &str) -> f32 {
    let entropy = term_entropy(term);
    let length_factor = ((term.chars().count() as f32) + 1.0).ln();
    entropy * (0.65 + 0.35 * length_factor)
}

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

fn select_informative_terms(
    terms: Vec<String>,
    max_terms: usize,
    index: HubFtsIndex,
) -> Vec<String> {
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

fn selected_terms(query: &str, index: HubFtsIndex) -> Vec<String> {
    let mut seen = HashSet::new();
    let deduped: Vec<String> = tokenize(query)
        .into_iter()
        .filter(|term| !term.is_empty() && seen.insert(term.clone()))
        .collect();

    let mut phrases = if index == HubFtsIndex::Words {
        compound_identifier_phrases(query)
    } else {
        Vec::new()
    };
    phrases.truncate(MAX_TERMS / 2);
    let budget = MAX_TERMS.saturating_sub(phrases.len());
    let mut selected = phrases;
    selected.extend(select_informative_terms(deduped, budget, index));
    if selected.is_empty() || index == HubFtsIndex::Trigram {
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
