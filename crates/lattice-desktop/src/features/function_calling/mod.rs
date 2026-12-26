//! # Function calling desktop shell facade
//!
//! Thin Tauri shell over [`lattice_chat::function_calling`]: Tauri command
//! handlers (`commands`, `plugin`) and DI wiring (`di`).

pub use lattice_chat::function_calling::{
    executor, registry, FunctionExecutorTrait, FunctionRegistryTrait,
};

pub mod commands;
pub mod di;
pub mod plugin;

#[cfg(test)]
mod desktop_tests;
