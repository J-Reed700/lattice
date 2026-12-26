//! # Explorer feature (desktop shell facade)
//!
//! Thin Tauri shell over [`lattice_explorer`]: keeps the `explorer` Tauri
//! plugin commands and re-exports the Tauri-free engine modules.

pub use lattice_explorer::{
    corpus_adapter, dto, edit, file_refs, folders, fs, index, prompt, repository, tools,
};

pub mod plugin;

#[cfg(test)]
mod desktop_tests;
