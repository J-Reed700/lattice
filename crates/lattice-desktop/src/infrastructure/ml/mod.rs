//! Shared machine-learning infrastructure.
//!
//! The embedding engine, the loaded-model pool and cache, and artifact
//! identity hashing are in the `lattice-llm` crate.

pub use lattice_audio::compute_device;
pub use lattice_llm::ml::artifact_identity;
pub mod embedding_generation;
pub mod tokenizer;
