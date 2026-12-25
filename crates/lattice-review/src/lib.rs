#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::panic))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![deny(unsafe_code)]

//! # Review (`lattice-review`) engine
//!
//! Tauri-free Review engine: git, document, and folder comparison rounds,
//! diffs, interdiffs, discussions, reanchoring, kept working-tree blobs,
//! forge pull/merge request sync & publishing, AI review passes, chat turn
//! integration, and live repository watching.
//!
//! Reads repositories, code hosts, and documents exclusively through
//! `lattice-core` ports (`GitOpenerPort`, `TextDiffPort`,
//! `ForgeRegistryPort`, `ReviewDocumentPort`); UI event emission is injected
//! via [`events::ReviewEvents`].

mod binding;
mod binding_repository;
mod diff_cache;
mod diffs;
pub mod discussions;
mod errors;
pub mod events;
mod filters;
mod fingerprint;
pub mod forge;
mod globs;
pub mod handoff;
mod interdiff;
mod kept;
mod lens_prompts;
mod notes;
pub mod pass;
mod prompt;
mod reanchor;
mod references;
mod repository;
pub mod service;
mod session;
mod snapshots;
mod sources;
mod tools;
pub mod turn;
mod unified;
mod watcher;

#[cfg(any(test, feature = "test-support"))]
#[allow(
    dead_code,
    unused_imports,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::panic
)]
pub mod tests;
