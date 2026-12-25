//! # Review (`git_review`) desktop shell facade
//!
//! Thin Tauri shell over [`lattice_review`]: Tauri command handlers
//! (`plugin`), DI registration (`di`), and main-window event emission
//! (`events::app_events`).

pub mod di;
pub use lattice_review::discussions;
pub mod events;
pub use lattice_review::forge;
pub use lattice_review::handoff;
pub use lattice_review::pass;
pub mod plugin;
pub use lattice_review::service;
pub use lattice_review::turn;

#[cfg(test)]
mod live_pass_eval;
