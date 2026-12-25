//! # LLM feature
//!
//! The desktop side of local and remote LLM inference: the Tauri commands,
//! the dependency wiring (`di`) and model download orchestration. The engine
//! (clients, catalog, system capabilities), the scheduler in front of each
//! backend and the instance pool of every loaded model are in the
//! `lattice-llm` crate, re-exported here where the desktop uses them.
//! `LLMPort` itself lives in `application/ports/`.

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
