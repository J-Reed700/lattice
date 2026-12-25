// Production code denies these lints in the workspace manifest. Tests may use
// panics and unwraps as assertion failure signals.
#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::string_slice))]
#![cfg_attr(test, allow(clippy::panic))]
#![deny(unsafe_code)]

//! # Lattice Indexing
//!
//! Document indexing pipeline, content extraction (PDF, DOCX, ODT, PPTX, XLSX,
//! HTML, plain text, audio delegation), semantic chunking, metadata extraction,
//! watched folders, library garbage collection, and vision OCR.
//!
//! This crate has **zero Tauri dependency**. Thin Tauri commands, DI wiring,
//! and the vault note sink live in `lattice-desktop`.

pub mod activity;
pub mod content_extraction_adapter;
pub mod dto;
pub mod engine;
pub mod folder_files;
pub mod library_gc;
pub mod library_owner;
pub mod mapper;
pub mod metadata_extraction;
pub mod ocr;
pub mod ports;
pub mod trait_def;
pub mod use_cases;
pub mod watched_folders;

#[cfg(any(test, feature = "test-support"))]
pub mod mocks;

pub use content_extraction_adapter::ContentExtractionAdapter;
pub use library_gc::{LibraryGc, SweepReport};
pub use trait_def::IndexStorageTrait;
