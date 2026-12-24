//! Shared machine-learning infrastructure.
//!
//! The embedding engine lives in `features/embedding/llama_cpp/`.

pub mod artifact_identity;
pub use lattice_audio::compute_device;
pub mod embedding_generation;
pub(crate) mod instance_pool;
pub(crate) mod model_cache;
pub mod tokenizer;
