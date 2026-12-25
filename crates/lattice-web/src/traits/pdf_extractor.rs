//! Runtime-neutral port for extracting readable text from a fetched PDF body.
//! The desktop composition root wires this to the library's PDF extractor so
//! web page reads reuse the same extractor without coupling `lattice-web` to
//! `indexing`.

use async_trait::async_trait;
use lattice_core::shared::error::Result;

#[async_trait]
pub trait PdfTextExtractor: Send + Sync {
    async fn extract_pdf_text(&self, pdf_bytes: Vec<u8>) -> Result<String>;
}
