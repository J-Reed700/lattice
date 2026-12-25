//! # Download feature
//!
//! Model file download pipeline: fetch model weights/config from a
//! remote source (HuggingFace, GitHub release, etc.), verify checksums,
//! track progress, persist download state, emit events for UI. The engine,
//! the manager, the download state repository and the vision projector fetch
//! are in the `lattice-llm` crate and re-exported here; the saga, the UI
//! event payloads and the Tauri surface are in this module.
//!
//! ## Public surface
//!
//! - `crate::features::download::download_repository` — download state repo
//! - `crate::features::download::engine` — DownloadEngine
//! - `crate::features::download::manager` — DownloadManagerService, which
//!   implements core's `DownloadManager` port
//! - `crate::features::download::saga` — DownloadSaga
//! - `crate::features::download::commands` — Tauri command handlers
//! - `crate::features::download::plugin::init()` — Tauri plugin
//! - `crate::features::download::events` — model download domain events
//!   and outbound UI event payloads
//! - `crate::features::download::vision_projector` — a catalog chat model's
//!   vision projector, fetched beside its weights on request
//!
//! Domain types (DownloadSession, DownloadError, DownloadedModel, the
//! DownloadedModelRepository port) live in the domain layer under
//! `lattice_core::domain::{download, models, repositories}` because the application layer and several other
//! features depend on them. The SQLite store of downloaded models is
//! `crate::infrastructure::persistence::repositories::downloaded_models`, and
//! artifact identity hashing is `crate::infrastructure::ml::artifact_identity`.
//!
//! No use cases here — download is orchestrated *through* the LLM and
//! model-management features, which own the model-download use cases.

pub use lattice_llm::download::activity;
pub mod commands;
pub use lattice_llm::download::download_repository;
pub use lattice_llm::download::engine;
pub mod events;
pub use lattice_llm::download::manager;
pub mod plugin;
pub mod saga;
pub use lattice_llm::download::vision_projector;

#[cfg(test)]
mod vision_projector_tests;
