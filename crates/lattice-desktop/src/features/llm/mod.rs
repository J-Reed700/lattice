//! # LLM feature
//!
//! Local and remote LLM inference: the engine (clients, catalog, system
//! capabilities), the scheduler in front of each backend, the instance pool
//! of every loaded model, and model download orchestration. `LLMPort` itself
//! lives in `application/ports/`.

pub(crate) use lattice_llm::llm::activity;
pub mod commands;
pub mod di;
pub use lattice_llm::llm::dto;
#[cfg(test)]
pub(crate) use lattice_llm::llm::fitting;
pub(crate) use lattice_llm::llm::instances;
pub(crate) use lattice_llm::llm::loading;
mod repository;
pub mod use_cases;
pub use lattice_llm::llm::warmup;

pub use lattice_llm::llm::cloud;
pub use lattice_llm::llm::engine;
pub use lattice_llm::llm::llama_cpp;
#[cfg(test)]
pub(crate) use lattice_llm::llm::scheduler;

#[cfg(test)]
mod delete_model_tests;
#[cfg(test)]
mod ollama_probe_tests;
