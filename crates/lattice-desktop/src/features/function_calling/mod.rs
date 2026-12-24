//! # Function calling desktop shell facade
//!
//! Thin Tauri shell over [`lattice_chat::function_calling`]: Tauri command
//! handlers (`commands`, `plugin`) and DI wiring (`di`).

pub use lattice_chat::function_calling::{
    executor, registry, trait_def, use_cases, FunctionExecutorTrait, FunctionRegistryTrait,
};

#[cfg(test)]
pub use lattice_chat::function_calling::mocks;

pub mod commands;
pub mod di;
pub mod plugin;

#[cfg(test)]
mod desktop_tests;
