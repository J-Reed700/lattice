//! CSV and TSV file extraction.

use super::types::{ContentMetadata, ExtractedContent};
use crate::engine::error::{IndexingError, Result};
use std::path::Path;
use tokio::io::{AsyncReadExt, BufReader};

/// Extract content from CSV or TSV files.
pub async fn extract_csv_file(path: &Path, mime_type: &str) -> Result<ExtractedContent> {
    super::check_file_readable(path).await?;

    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| IndexingError::Io {
            message: e.to_string(),
            kind: format!("{:?}", e.kind()),
        })?;

    let mut reader = BufReader::new(file);
    let mut csv_content = String::new();
    reader
        .read_to_string(&mut csv_content)
        .await
        .map_err(|e| IndexingError::Io {
            message: e.to_string(),
            kind: format!("{:?}", e.kind()),
        })?;

    let delimiter = if mime_type == "text/tab-separated-values" {
        '\t'
    } else {
        ','
    };

    let (processed_text, word_count, char_count) = tokio::task::spawn_blocking(move || {
        let processed = format_csv_for_search(&csv_content, delimiter);
        let word_count = processed.split_whitespace().count();
        let char_count = processed.chars().count();
        (processed, word_count, char_count)
    })
    .await
    .map_err(|e| IndexingError::ContentExtraction {
        path: path.display().to_string(),
        reason: format!("CSV extraction task failed: {e}"),
    })?;

    let metadata = ContentMetadata {
        page_count: None,
        word_count,
        char_count,
        language: None,
    };

    Ok(ExtractedContent {
        text: processed_text,
        mime_type: mime_type.to_string(),
        metadata,
        page_ranges: vec![],
        needs_ocr: Vec::new(),
        ocr_pages: Vec::new(),
    })
}

/// Format CSV content for better searchability.
///
/// Converts CSV rows into "header: value" format for better semantic search,
/// streaming directly into a single pre-allocated `String`.
fn format_csv_for_search(csv: &str, delimiter: char) -> String {
    let mut lines = csv.lines();
    let Some(header_line) = lines.next() else {
        return String::new();
    };

    let headers: Vec<&str> = header_line.split(delimiter).map(str::trim).collect();
    if headers.is_empty() {
        return csv.to_string();
    }

    let mut out = String::with_capacity(csv.len().saturating_mul(2));

    for line in lines {
        if line.trim().is_empty() {
            continue;
        }

        let row_start = out.len();
        let mut wrote_cell = false;
        for (i, raw_value) in line.split(delimiter).enumerate() {
            let Some(&header) = headers.get(i) else {
                break;
            };
            let value = raw_value.trim();
            if value.is_empty() {
                continue;
            }
            if !wrote_cell {
                if row_start > 0 {
                    out.push('\n');
                }
                wrote_cell = true;
            } else {
                out.push_str(", ");
            }
            out.push_str(header);
            out.push_str(": ");
            out.push_str(value);
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[tokio::test]
    async fn test_csv_extraction() {
        let mut temp_file = NamedTempFile::new().unwrap();
        writeln!(temp_file, "Name,Age,City").unwrap();
        writeln!(temp_file, "Alice,30,NYC").unwrap();
        writeln!(temp_file, "Bob,25,SF").unwrap();

        let path = temp_file.path().with_extension("csv");
        std::fs::copy(temp_file.path(), &path).unwrap();

        let result = extract_csv_file(&path, "text/csv").await;

        assert!(result.is_ok());
        let content = result.unwrap();
        assert!(content.text.contains("Name: Alice"));
        assert!(content.text.contains("Age: 30"));
        assert!(content.text.contains("City: NYC"));
        assert_eq!(content.mime_type, "text/csv");

        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn test_csv_formatting() {
        let csv = "Name,Age\nAlice,30\n\nBob,25\nCharlie,";
        let formatted = format_csv_for_search(csv, ',');

        assert_eq!(
            formatted,
            "Name: Alice, Age: 30\nName: Bob, Age: 25\nName: Charlie"
        );
    }
}
