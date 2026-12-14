//! A passage store's full-text index behind the core `TextSearchPort`, so
//! the one hybrid search ranks a passage index's `bm25` branch exactly as it
//! ranks the library's.
//!
//! No orchestration lives here: dense and lexical fusion is the hybrid
//! search's, built over this and the vectors file by `HybridSearchFactory`.
//! The scope is the port's `allowed_document_ids`, the document keys a search
//! keeps to; a passage index has no spaces, so `space_id` is ignored.
//!
//! The port's write methods belong to the library's indexer, which the
//! hybrid search never calls; a passage index is written by its own build, so
//! they refuse with an error naming the store.

use super::store::{Passage, PassageStore};
use async_trait::async_trait;
use lattice_core::application::contracts::search::SearchResultRecord;
use lattice_core::application::ports::TextSearchPort;
use lattice_core::shared::{AppError, Result};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Maximum unique OR terms emitted into a single SQLite FTS5 `MATCH` expression.
///
/// Resource & query-latency guard: FTS5 uses its own query parser (`fts5ExprNew`)
/// and opens an inverted posting-list cursor per `OR` term. Bounding a single
/// `MATCH` expression to `256` unique terms prevents unbounded FTS5 posting-list
/// scan latency and parser memory growth on multi-kilobyte pasted queries while
/// keeping all content identifiers ahead of stopwords (callers needing more
/// terms batch across multiple FTS5 queries).
pub(super) const MAX_TERMS: usize = 256;

/// Closed-class English grammatical stopwords (sorted for binary search) that
/// should not crowd out technical identifiers when prioritizing query terms.
pub(super) const COMMON_STOPWORDS: &[&str] = &[
    "about",
    "after",
    "all",
    "also",
    "am",
    "an",
    "and",
    "any",
    "are",
    "as",
    "at",
    "be",
    "because",
    "been",
    "before",
    "being",
    "between",
    "both",
    "but",
    "by",
    "can",
    "could",
    "did",
    "do",
    "does",
    "doing",
    "done",
    "during",
    "each",
    "either",
    "for",
    "from",
    "further",
    "had",
    "has",
    "have",
    "having",
    "he",
    "her",
    "here",
    "hers",
    "herself",
    "him",
    "himself",
    "his",
    "how",
    "however",
    "if",
    "in",
    "into",
    "is",
    "it",
    "its",
    "itself",
    "just",
    "may",
    "me",
    "might",
    "more",
    "most",
    "must",
    "my",
    "myself",
    "neither",
    "no",
    "nor",
    "not",
    "now",
    "of",
    "off",
    "on",
    "once",
    "only",
    "onto",
    "or",
    "other",
    "our",
    "ours",
    "ourselves",
    "out",
    "over",
    "own",
    "same",
    "shall",
    "she",
    "should",
    "since",
    "so",
    "some",
    "such",
    "than",
    "that",
    "the",
    "their",
    "theirs",
    "them",
    "themselves",
    "then",
    "there",
    "therefore",
    "these",
    "they",
    "this",
    "those",
    "though",
    "through",
    "thus",
    "to",
    "too",
    "under",
    "until",
    "up",
    "upon",
    "us",
    "very",
    "was",
    "we",
    "were",
    "what",
    "when",
    "where",
    "whether",
    "which",
    "while",
    "who",
    "whom",
    "whose",
    "why",
    "will",
    "with",
    "within",
    "without",
    "would",
    "yet",
    "you",
    "your",
    "yours",
    "yourself",
    "yourselves",
];

fn is_common_stopword(term: &str) -> bool {
    COMMON_STOPWORDS.binary_search(&term).is_ok()
}

/// How a query's words match the words a store indexed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum WordMatch {
    /// Words of four characters or more also match as a prefix, so `retry`
    /// finds `retry_policy`: for code, where one identifier is part of
    /// another.
    #[default]
    Prefix,
    /// A word matches only itself, as the library's full-text search matches
    /// it: for prose, where `mineral1` is not `mineral169` and `test` is not
    /// `testament`.
    Whole,
}

/// The terms [`match_words`] matches `query` by, in order: distinct lower-case
/// words of two characters or more with non-stopword content terms prioritized
/// ahead of common English stopwords so leading stopwords never crowd out
/// technical identifiers, up to [`MAX_TERMS`].
pub fn query_terms(query: &str) -> Vec<String> {
    let mut seen_content = HashSet::new();
    let mut content_terms = Vec::new();
    let mut seen_stopwords = HashSet::new();
    let mut stopword_terms = Vec::new();

    for raw in query.split(|c: char| !(c.is_alphanumeric() || c == '_')) {
        if raw.chars().count() < 2 {
            continue;
        }
        let term = raw.to_lowercase();
        if is_common_stopword(&term) {
            if stopword_terms.len() < MAX_TERMS && seen_stopwords.insert(term.clone()) {
                stopword_terms.push(term);
            }
        } else if content_terms.len() < MAX_TERMS && seen_content.insert(term.clone()) {
            content_terms.push(term);
        }
    }

    for term in stopword_terms {
        if content_terms.len() >= MAX_TERMS {
            break;
        }
        content_terms.push(term);
    }
    content_terms
}

/// An FTS5 `MATCH` expression for free text: every word as a quoted literal
/// (so nothing in it can act as an operator), joined with `OR`. Words of four
/// characters or more also match as a prefix, so `retry` finds `retry_policy`.
pub fn match_expression(query: &str) -> Option<String> {
    match_words(query, WordMatch::Prefix)
}

/// [`match_expression`], with `words` deciding whether a word also matches
/// as a prefix.
pub fn match_words(query: &str, words: WordMatch) -> Option<String> {
    let terms: Vec<String> = query_terms(query)
        .into_iter()
        .map(|term| {
            let quoted = format!("\"{}\"", term.replace('"', "\"\""));
            if words == WordMatch::Prefix && term.chars().count() >= 4 {
                format!("{quoted}*")
            } else {
                quoted
            }
        })
        .collect();
    (!terms.is_empty()).then(|| terms.join(" OR "))
}

/// A word as the store's tokenizer keeps it in the vocabulary: lower case,
/// Latin diacritics removed (`unicode61`'s default). A term looked up in
/// [`PassageStore::term_counts`] has to be in this form to be found.
pub fn indexed_term(word: &str) -> String {
    lattice_core::shared::text::fold_diacritics(&word.to_lowercase())
}

/// The store's FTS5 index as a text search.
pub struct PassageTextSearch {
    store: Arc<PassageStore>,
    words: WordMatch,
}

impl PassageTextSearch {
    /// Words of four characters or more also match as a prefix.
    pub fn new(store: Arc<PassageStore>) -> Self {
        Self {
            store,
            words: WordMatch::Prefix,
        }
    }

    /// The same search, matching a query's words as `words` says.
    pub fn matching(mut self, words: WordMatch) -> Self {
        self.words = words;
        self
    }

    fn read_only(&self) -> AppError {
        AppError::InvalidInput(format!(
            "The passage index in {} is written by its own build, not through text search",
            self.store.dir().display()
        ))
    }
}

#[async_trait]
impl TextSearchPort for PassageTextSearch {
    async fn search(&self, query: &str, top_k: usize) -> Result<Vec<SearchResultRecord>> {
        self.search_scoped(query, top_k, None, None).await
    }

    /// Passages best by `bm25` first. A record's document is its passage's
    /// document key; its score is `-bm25` scaled so the best is 1, as the
    /// library's text search reports it.
    async fn search_scoped(
        &self,
        query: &str,
        top_k: usize,
        _space_id: Option<&str>,
        allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        if top_k == 0 || allowed_document_ids.is_some_and(HashSet::is_empty) {
            return Ok(Vec::new());
        }
        let Some(expression) = match_words(query, self.words) else {
            return Ok(Vec::new());
        };
        let ranked = self
            .store
            .full_text(&expression, allowed_document_ids, top_k)
            .await?;
        let ids: Vec<i64> = ranked.iter().map(|(id, _)| *id).collect();
        let mut rows: HashMap<i64, Passage> = self
            .store
            .by_ids(&ids)
            .await?
            .into_iter()
            .map(|passage| (passage.id, passage))
            .collect();
        let best = ranked
            .iter()
            .map(|(_, bm25)| (-bm25).max(0.0))
            .fold(0.0, f64::max);
        Ok(ranked
            .into_iter()
            .filter_map(|(id, bm25)| {
                let passage = rows.remove(&id)?;
                let raw = (-bm25).max(0.0);
                let score = if best > 0.0 { raw / best } else { 0.0 };
                Some(SearchResultRecord {
                    doc_id: passage.document,
                    chunk_id: id.to_string(),
                    score: score as f32,
                    content: passage.text,
                })
            })
            .collect())
    }

    async fn index_document(&self, _id: &str, _content: &str) -> Result<()> {
        Err(self.read_only())
    }

    async fn index_batch(&self, _documents: &[(&str, &str)]) -> Result<()> {
        Err(self.read_only())
    }

    async fn remove_document(&self, _id: &str) -> Result<()> {
        Err(self.read_only())
    }

    async fn clear(&self) -> Result<()> {
        Err(self.read_only())
    }

    async fn count(&self) -> Result<usize> {
        Ok(self.store.counts("").await?.passages_total as usize)
    }
}
