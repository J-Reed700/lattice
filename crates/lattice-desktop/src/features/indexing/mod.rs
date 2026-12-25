//! # Indexing feature (desktop shell)
//!
//! The indexing engine, content extractors, chunking, watched folders, library
//! GC, and use cases live in [`lattice_indexing`]. This module re-exports them
//! and keeps only the thin Tauri command handlers, DI composition wiring, and
//! vault note sink adapter.

pub use lattice_indexing::{
    activity, content_extraction_adapter, dto, engine, folder_files, library_gc, library_owner,
    mapper, trait_def, use_cases, watched_folders, ContentExtractionAdapter, IndexStorageTrait,
    LibraryGc, SweepReport,
};

#[cfg(test)]
pub use lattice_indexing::mocks;

pub mod commands;
pub mod di;
pub mod note_index_sink;

#[cfg(test)]
mod integration_tests;
