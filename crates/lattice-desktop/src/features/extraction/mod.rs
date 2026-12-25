//! # Extraction feature
//!
//! Wikilink parsing and document-title extraction. Despite the name,
//! this feature is NOT about file-content extraction (PDF/DOCX/etc.).
//! The file-content extractors live in `lattice-indexing`
//! (`engine/extraction/`), and the markup reading they share in `lattice-core`
//! (`shared/extraction/`). Self-contained vertical slice.
//!
//! ## Public surface
//!
//! - `crate::features::extraction::dto` — extraction DTOs
//! - `crate::features::extraction::use_cases` — wikilink / title use cases
//! - `crate::features::extraction::commands` — Tauri command handlers
//! - `crate::features::extraction::plugin::init()` — Tauri plugin
//!
//! `ContentExtractionPort` stays in `application/ports/`.

pub mod commands;
pub mod di;
pub mod dto;
pub mod plugin;
pub mod use_cases;
