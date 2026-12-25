//! # Conversation desktop shell facade
//!
//! Thin Tauri shell over [`lattice_chat::conversation`]: Tauri command handlers
//! (`commands`, `plugin`, `plugin_impl`), DI wiring (`di`), and Tauri window
//! stream adapters (`chat::desktop`, `branching`).

pub use lattice_chat::conversation::{
    activity, branching_dto, code_tangent, compaction, context_repository, dto, handoff,
    knowledge_dto, mapper, memory, memory_details, memory_dto, message_bookmark_dto,
    model_availability, queries, repository, service, space_dto, space_repository, starters,
    starters_dto, starters_repository, synthesis, tangent_dto, trait_def, use_cases, workspace_dto,
    ConversationServiceTrait,
};

#[cfg(test)]
pub use lattice_chat::conversation::mocks;

pub mod branching;
pub mod chat;
pub mod commands;
pub mod di;
pub mod plugin;
pub mod plugin_impl;

#[cfg(test)]
mod desktop_tests;
