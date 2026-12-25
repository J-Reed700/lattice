//! Content extraction infrastructure.
//!
//! Hosts `link_parser` (wikilink/title extraction), shared with the
//! extraction and mentions features, and re-exports `html_text` (HTML to readable
//! text) from `lattice-core`.
//!
//! File-content extractors (PDF, DOCX, HTML, etc.) live in `lattice-indexing`
//! (`engine/extraction/`) and are consumed here via
//! `crate::features::indexing::engine::extraction`.

pub use lattice_core::shared::extraction::html_text;
pub mod link_parser;

pub use link_parser::{DocumentInfo, LinkParser, WikiLink};
