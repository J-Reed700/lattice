//! Interfaces layer: shared Tauri commands, DI container, IPC DTOs, and settings side effects.

// Commands module - now public to allow bindings generation
// Used by both IPC domain adapters (internal) and export_bindings binary (external)
pub mod commands;
pub mod di;
pub mod dto;
pub mod settings_side_effects;

pub use commands::*;
pub use di::Container;
