//! # Web feature (desktop shell facade)
//!
//! Thin Tauri shell over [`lattice_web`]: commands, plugin registration, DI
//! wiring, the hidden-webview [`services::browser_reader::BrowserReader`], and
//! the private `lattice-snapshot` / `lattice-image` URL-scheme protocol
//! handlers.

pub mod commands;
pub mod di;
pub use lattice_web::domain;
pub use lattice_web::dto;
pub mod images;
pub mod plugin;
pub mod services;
pub mod snapshots;
pub use lattice_web::sources;
pub use lattice_web::traits;
pub use lattice_web::use_cases;

#[cfg(test)]
pub use lattice_web::mocks;

pub use lattice_web::{
    ArticleExtractorServiceTrait, WebArchiveServiceTrait, WebCaptureServiceTrait,
    WebIngestionResult, WebIngestionServiceTrait,
};
