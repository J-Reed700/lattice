//! Shared types for content extraction.

use std::borrow::Cow;

use lattice_core::shared::text::normalize_typographic_text;
use serde::{Deserialize, Serialize};

/// Extracted content from a document with metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedContent {
    /// The extracted text content
    pub text: String,
    /// MIME type of the source document
    pub mime_type: String,
    /// Metadata about the extracted content
    pub metadata: ContentMetadata,
    /// Page ranges: (page_num, start_pos, end_pos) in the text
    pub page_ranges: Vec<(usize, usize, usize)>,
    /// One-based pages that carry an image but no selectable text, and that no
    /// OCR provider recognized. The document is still indexed; these pages are
    /// simply not represented in `text`, so a caller can offer to re-run them
    /// once a vision model is installed. Empty for every non-paged format.
    #[serde(default)]
    pub needs_ocr: Vec<u32>,
    /// One-based pages whose text came from OCR rather than the text layer.
    /// Their chunks are marked so a reader knows the passage may hold
    /// recognition errors. Empty for every non-paged format.
    #[serde(default)]
    pub ocr_pages: Vec<u32>,
}

impl ExtractedContent {
    /// Decompose Unicode typographic presentation-form ligatures, strip soft
    /// hyphens, and normalize non-breaking spaces across the extracted text,
    /// keeping `page_ranges` byte offsets and text counts exact.
    ///
    /// Zero-allocation fast path when `self.text` is already normalized.
    pub(super) fn normalize_typographic_text(&mut self) {
        if self.page_ranges.is_empty() {
            if let Cow::Owned(cleaned) = normalize_typographic_text(&self.text) {
                self.metadata.word_count = cleaned.split_whitespace().count();
                self.metadata.char_count = cleaned.chars().count();
                self.text = cleaned;
            }
            return;
        }

        if matches!(normalize_typographic_text(&self.text), Cow::Borrowed(_)) {
            return;
        }

        let mut rebuilt = String::with_capacity(self.text.len());
        let mut updated_ranges = Vec::with_capacity(self.page_ranges.len());
        for &(page, start, end) in &self.page_ranges {
            let Some(slice) = self.text.get(start..end) else {
                return;
            };
            let new_start = rebuilt.len();
            rebuilt.push_str(&normalize_typographic_text(slice));
            updated_ranges.push((page, new_start, rebuilt.len()));
        }
        self.metadata.word_count = rebuilt.split_whitespace().count();
        self.metadata.char_count = rebuilt.chars().count();
        self.text = rebuilt;
        self.page_ranges = updated_ranges;
    }
}

/// Metadata about extracted content.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentMetadata {
    /// Number of pages in the document (if applicable)
    pub page_count: Option<usize>,
    /// Number of words in the extracted text
    pub word_count: usize,
    /// Number of characters in the extracted text
    pub char_count: usize,
    /// Detected language (if applicable)
    pub language: Option<String>,
}
