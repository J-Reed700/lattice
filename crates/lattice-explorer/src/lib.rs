#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::panic))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![deny(unsafe_code)]

//! # Explorer (`lattice-explorer`) engine
//!
//! A folder from disk beside a chat. The folder is read live; the index in
//! [`index`] only adds search by meaning on top, kept outside the folder. The
//! person, not the model, can edit and save a file in it ([`edit`]), and that
//! is the only way Lattice writes to the folder.
//! Every path is resolved through core's `shared::fs::scope::Scope`, the
//! boundary the other features that read a folder share.
//!
//! ## Public surface
//!
//! - [`dto`] — wire types shared with the frontend
//! - [`fs`] — listing, reading, search and find, bounded and `.gitignore`-aware
//! - [`edit`] — saving an edited file: fingerprint check, atomic replace
//! - [`tools`] — the model's `list_directory` / `read_file` / `search_files` /
//!   `find_files`
//! - [`prompt`] — the folder block an Explorer turn's prompt carries
//! - [`repository`] — `conversations.explorer_root` and `explorer_folders`
//! - [`folders`] — the folders list: rows, threads and each folder's index
//! - [`index`] — the open folder's semantic index and `search_folder`
//! - [`corpus_adapter`] — Explorer provider for `lattice-core`'s corpus ports

pub mod corpus_adapter;
pub mod dto;
pub mod edit;
pub mod file_refs;
pub mod folders;
pub mod fs;
pub mod index;
pub mod prompt;
pub mod repository;
pub mod tools;

#[cfg(test)]
mod folders_tests;
#[cfg(test)]
mod locate_tests;
#[cfg(test)]
mod tests;
