//! Reads the text of a PDF found on the web with the extractor the library
//! indexes PDFs with, so a PDF reads the same wherever it came from.

use lattice_core::shared::error::{AppError, Result};

use crate::features::indexing::engine::extraction::ContentExtractor;
use crate::features::web::traits::PdfTextExtractor;

pub struct LibraryPdf;

#[async_trait::async_trait]
impl PdfTextExtractor for LibraryPdf {
    async fn extract_pdf_text(&self, pdf_bytes: Vec<u8>) -> Result<String> {
        // The extractor reads files, so the bytes are held in one while it runs.
        let file = tokio::task::spawn_blocking(move || -> std::io::Result<tempfile::TempPath> {
            let mut file = tempfile::Builder::new().suffix(".pdf").tempfile()?;
            std::io::Write::write_all(&mut file, &pdf_bytes)?;
            Ok(file.into_temp_path())
        })
        .await
        .map_err(|error| AppError::Other(format!("Could not hold the PDF to read it: {error}")))?
        .map_err(|error| AppError::Other(format!("Could not hold the PDF to read it: {error}")))?;
        let extracted = ContentExtractor::new()
            .extract_from_file(&file)
            .await
            .map_err(|error| AppError::Other(format!("Could not read the PDF's text: {error}")))?;
        Ok(extracted.text.trim().to_string())
    }
}

#[cfg(test)]
#[path = "library_pdf_tests.rs"]
mod tests;
