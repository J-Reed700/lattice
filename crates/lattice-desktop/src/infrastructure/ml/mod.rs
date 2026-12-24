//! Shared machine-learning infrastructure.
//!
//! The embedding engine lives in `features/embedding/llama_cpp/`.

pub use lattice_llm::ml::artifact_identity;
pub mod compute_device;
pub mod embedding_generation;
pub mod tokenizer;
