//! # Embedding feature
//!
//! Text embedding generation on a bundled llama-server, plus persistence of
//! embeddings tied to document chunks. One of the most cross-consumed
//! features in the app — search, indexing, qa, and mentions all depend on the
//! shared ports this feature provides. Generation is in the `lattice-llm`
//! crate and re-exported here; persistence, the Tauri surface and the
//! dependency wiring are in this module.
//!
//! ## Public surface
//!
//! - `crate::features::embedding::dto` — embedding DTOs
//! - `crate::features::embedding::use_cases` — embedding use cases
//! - `crate::features::embedding::llama_cpp` — LlamaEmbeddingService, the `EmbeddingPort` on llama-server
//! - `crate::features::embedding::input_policy` — tokenizer-based passage splitting
//! - `crate::features::embedding::prefixes` — per-family query/document instruction prefixes
//! - `crate::features::embedding::repository` — Embedding, EmbeddingRepository (port impl)
//! - `crate::features::embedding::service` — DynamicEmbedding, the port over the loaded model
//! - `crate::features::embedding::commands` — Tauri command handlers
//! - `crate::features::embedding::plugin::init()` — Tauri plugin
//!
//! Ports (EmbeddingPort, EmbeddingRepositoryPort, UnavailableEmbedding)
//! stay in `application/ports/`.

pub(crate) use lattice_llm::embedding::activity;
pub mod commands;
pub mod di;
pub use lattice_llm::embedding::dto;
pub use lattice_llm::embedding::input_policy;
pub use lattice_llm::embedding::llama_cpp;
pub(crate) use lattice_llm::embedding::loading;
pub mod plugin;
pub use lattice_llm::embedding::prefixes;
pub mod repository;
pub(crate) use lattice_llm::embedding::runtime;
pub use lattice_llm::embedding::service;
pub use lattice_llm::embedding::use_cases;

#[cfg(test)]
pub use lattice_llm::embedding::mocks;

#[cfg(any(test, feature = "test-support"))]
pub mod mock_repository;

#[cfg(test)]
mod loading_tests;
