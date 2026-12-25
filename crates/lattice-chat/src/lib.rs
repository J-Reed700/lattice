#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::panic))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![deny(unsafe_code)]

//! Tauri-free Chat, Search, and Function Calling engine.
//!
//! Contains the domain-orchestration, persistence, retrieval, and tool-execution
//! engines extracted from `lattice-desktop`:
//! - [`conversation`]: persistent conversations, memory & compaction, branching,
//!   synthesis, and the transport-independent RAG chat turn pipeline.
//! - [`search`]: hybrid vector/BM25/recency search, query classification, HyDE,
//!   reranking primitives, and vector index persistence/runtime binding.
//! - [`function_calling`]: LLM tool registry, execution engine, and built-in
//!   tool handlers.

pub mod conversation;
pub mod function_calling;
pub mod search;

#[cfg(any(test, feature = "test-support"))]
pub mod testing;
