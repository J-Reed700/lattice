//! Search records exchanged through application ports, the search DTOs the
//! frontend, chat and the tool executor send, the library search's ranked
//! branches and reranked lists, and the one weighted reciprocal-rank fusion
//! every rank-fusing path in the app shares.

use crate::domain::entities::search_result::SearchResult;
use serde::{Deserialize, Serialize};

mod dto;
pub mod engine;
mod fusion;
mod ranking;

pub use dto::{
    CacheStatsDto, EnhancedSearchResponse, RecencySearchOptions, SearchModeDto, SearchOptions,
    SearchRequestDto, SearchResponseDto, SearchResultDto,
};
pub use fusion::{
    fuse_convex, fuse_scored, FusionResult, FusionStrategy, ReciprocalRankFusion, ScoredBranch,
    ScoredEntry, WeightedRanking,
};
pub use ranking::{BranchKind, QueryBranches, RankedBranch, RerankOptions, Reranked};

/// Bounded catalog evidence for planning document retrieval. The preview is
/// actual opening text, never a generated summary.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CorpusDocument {
    pub id: String,
    pub name: String,
    pub opening: String,
    /// Number read from an explicit opening heading (e.g. "Chapter 100").
    /// Never inferred from vector similarity or upload order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chapter_number: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_context: Option<crate::domain::value_objects::source_context::SourceContext>,
    #[serde(default)]
    pub sections: Vec<String>,
}

impl CorpusDocument {
    pub fn opening_chapter_number(opening: &str) -> Option<u32> {
        let mut words = opening.split_whitespace();
        let heading = words.next()?;
        if !["chapter", "part", "volume", "book"]
            .iter()
            .any(|label| heading.eq_ignore_ascii_case(label))
        {
            return None;
        }
        words.next()?.trim_end_matches(['.', ':']).parse().ok()
    }
}

#[derive(Debug, Clone)]
pub struct CorpusPassage {
    pub id: String,
    pub document_id: String,
    pub name: String,
    pub path: String,
    pub content: String,
    pub chunk_index: usize,
    pub section: Option<String>,
    pub page_number: Option<u32>,
    /// Read off a scanned page by OCR.
    pub from_ocr: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SearchResultRecord {
    pub doc_id: String,
    pub chunk_id: String,
    pub score: f32,
    pub content: String,
}

impl From<SearchResultRecord> for SearchResult {
    fn from(record: SearchResultRecord) -> Self {
        let document_id = (!record.chunk_id.is_empty()).then(|| record.doc_id.clone());
        let id = if record.chunk_id.is_empty() {
            record.doc_id
        } else {
            record.chunk_id
        };
        // Match the search mapper's fallback policy and uphold domain score invariants.
        let score = if record.score.is_finite() {
            record.score
        } else {
            0.0
        };
        Self::with_metadata(id, score, Some(record.content), document_id, None, None)
            .unwrap_or_else(|_| Self::default_invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conversion_preserves_document_and_chunk_identity() {
        for chunk_id in ["", "chunk-1"] {
            let result = SearchResult::from(SearchResultRecord {
                doc_id: "doc-1".into(),
                chunk_id: chunk_id.into(),
                score: 1.5,
                content: "text".into(),
            });
            assert_eq!(
                result.id(),
                if chunk_id.is_empty() {
                    "doc-1"
                } else {
                    chunk_id
                }
            );
            assert_eq!(
                result.document_id(),
                if chunk_id.is_empty() {
                    None
                } else {
                    Some("doc-1")
                }
            );
            assert_eq!(result.score(), 1.0);
            assert_eq!(result.snippet(), Some("text"));
        }
    }

    #[test]
    fn conversion_does_not_admit_nonfinite_scores() {
        for score in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let result = SearchResult::from(SearchResultRecord {
                doc_id: "doc-1".into(),
                chunk_id: String::new(),
                score,
                content: String::new(),
            });
            assert_eq!(result.score(), 0.0);
        }
    }
}
