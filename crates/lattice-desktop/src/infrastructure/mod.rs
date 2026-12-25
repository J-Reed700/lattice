//! Reusable technical implementations and application lifecycle support.
//!
//! - `adapters`: implementations of shared application ports
//! - `events`: in-process commands, broadcast notifications, and event bridges
//! - `fs_watch`: debounced watching of a directory tree, for the features that
//!   follow files on disk
//! - `llama_server`: the handle of a running bundled llama-server, from
//!   `lattice-llm`
//! - `ml`: the Candle device choice, the tokenizer loader, embedding
//!   generations, and `lattice-llm`'s artifact identity
//! - `passage_index`: per-directory passage indexes on disk (store, chunkers,
//!   embedding loop, vectors file) that features build and search
//! - `persistence`: SQLite setup, migrations, and cross-feature repositories
//! - `setup`: directories, database, tracing and tokenizer setup steps, and the
//!   renderer shutdown hook; the startup sequence is in `crate::bootstrap`
//! - Other named modules own filesystem, security, and observability work.
//!
//! Feature-specific loaders and repositories belong with their owning feature.
//! Domain and application modules depend on ports rather than these drivers.

pub mod adapters;
pub mod crash;
pub mod events;
pub mod extraction;
pub mod file_system;
pub use lattice_core::shared::fs_watch;
pub use lattice_llm::llama_server;
pub mod ml;
pub mod observability;
pub use lattice_index::passage_index;
pub mod persistence;
pub mod security;
pub mod services;
pub mod setup;
pub mod storage;
pub use lattice_index::vector_index;
