#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![cfg_attr(test, allow(clippy::panic))]
#![deny(unsafe_code)]

pub mod chunk;
pub mod document;
pub mod embedding;
pub mod file_intents;
pub mod mappers;
pub mod memory_ledger;
pub mod memory_page;
pub mod mentions;
pub mod watched_files;
pub mod workspace_notes;
