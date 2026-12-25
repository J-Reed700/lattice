//! Hybrid retrieval combining vector (USearch HNSW), keyword (SQLite FTS5
//! BM25), filename, and recency search — with weighted reciprocal-rank fusion,
//! HyDE query expansion, and optional reranking.

pub mod engine;
pub mod enrichment_service;
pub mod hyde;
pub mod mapper;
pub mod query_cache;
pub mod repository;
pub mod reranker_setup;
pub mod trait_def;
pub mod use_cases;

#[cfg(any(test, feature = "test-support"))]
pub mod mocks;
