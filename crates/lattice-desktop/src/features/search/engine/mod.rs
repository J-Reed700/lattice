//! Search engine facade re-exporting [`lattice_chat::search::engine`] alongside
//! the desktop-specific `llama_reranker` sidecar adapter.

pub use lattice_chat::search::engine::*;

pub mod llama_reranker;
