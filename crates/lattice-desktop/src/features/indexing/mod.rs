//! # Indexing feature (desktop shell)
//!
//! The indexing engine, content extractors, chunking, watched folders, library
//! GC, and use cases live in [`lattice_indexing`]. This module re-exports them
//! and keeps only the thin Tauri command handlers, DI composition wiring, and
//! vault note sink adapter.

pub use lattice_indexing::{
    content_extraction_adapter, dto, engine, library_gc, library_owner, use_cases, watched_folders,
    LibraryGc,
};

pub mod commands;
pub mod di;
pub mod note_index_sink;

#[cfg(test)]
mod integration_tests;
