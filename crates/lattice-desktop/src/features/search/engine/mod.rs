//! Local search engine: USearch HNSW vector search, SQLite FTS5 BM25 keyword search,
//! hybrid rank fusion, optional cross-encoder reranking, and recency scoring.

pub mod bm25;
pub mod fts_query;
pub mod profiler;
pub mod recency;
mod repository;
pub mod reranker;
pub mod snippet;

// Directory-backed sub-modules.
pub mod llama_reranker;
pub mod text_search;
pub mod vector_search;

pub use bm25::BM25Search;
pub use profiler::{PerformanceMetrics, Profiler};
pub use recency::{RecencyConfig, RecencyScorer};
pub use reranker::{fuse_rerank_order, FusedCandidate, RerankResult, Reranker};
