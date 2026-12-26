//! # Backup feature (desktop shell facade)
//!
//! Thin Tauri shell over [`lattice_backup`]: keeps Tauri command handlers,
//! native dialog pickers, and DI registration while re-exporting the
//! Tauri-free backup and encrypted-archive engine modules.

pub use lattice_backup::{
    adapter, archive, database_repository, dto, export_repository, scheduler, use_cases,
};

pub mod commands;
pub mod di;
pub mod plugin;
