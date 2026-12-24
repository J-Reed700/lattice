#![cfg_attr(test, allow(clippy::unwrap_used))]
#![cfg_attr(test, allow(clippy::expect_used))]
#![cfg_attr(test, allow(clippy::unwrap_in_result))]
#![cfg_attr(test, allow(clippy::indexing_slicing))]
#![cfg_attr(test, allow(clippy::panic))]
#![deny(unsafe_code)]

//! Tauri-free web ingestion, Readability article extraction, frozen web
//! snapshots, source finding & provenance, and chat image pipelines.
//!
//! Runtime integrations that require a live desktop shell (hidden webview
//! [`traits::BrowserPageReader`], PDF extraction [`traits::PdfTextExtractor`],
//! process-wide [`traits::FileIntentJournal`], and window event emission) are
//! injected through traits and callbacks so this crate has zero `tauri`
//! dependency.

pub mod domain;
pub mod dto;
pub mod images;
#[cfg(any(test, feature = "test-support"))]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
pub mod mocks;
pub mod services;
pub mod snapshots;
pub mod sources;
pub mod traits;
pub mod use_cases;

pub use traits::{
    ArticleExtractorServiceTrait, BrowserDomPage, BrowserPage, BrowserPageReader,
    FileIntentJournal, FileIntentRecord, PdfTextExtractor, WebArchiveServiceTrait,
    WebCaptureServiceTrait, WebIngestionResult, WebIngestionServiceTrait,
};
