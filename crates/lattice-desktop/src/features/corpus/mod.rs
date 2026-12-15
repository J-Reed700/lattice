//! # Corpus feature
//!
//! Unified, provider-agnostic facade over heterogeneous corpus sources
//! (`library`, `explorer`, and future providers).
//!
//! Depends exclusively on `lattice_core` domain/contracts/ports and exposes
//! the orthogonal `"corpus"` Tauri plugin. Concrete provider adapters live in
//! their owning features and are composed at the DI composition root.

pub mod di;
pub mod plugin;
pub mod service;

#[cfg(test)]
mod tests;
