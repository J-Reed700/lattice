//! Rich Text Format (RTF) extraction.

use super::types::{ContentMetadata, ExtractedContent};
use crate::engine::error::{IndexingError, Result};
use std::path::Path;
use tokio::io::{AsyncReadExt, BufReader};

/// Extract content from RTF files.
pub async fn extract_rtf(path: &Path) -> Result<ExtractedContent> {
    super::check_file_readable(path).await?;

    let file = tokio::fs::File::open(path)
        .await
        .map_err(|e| IndexingError::Io {
            message: e.to_string(),
            kind: format!("{:?}", e.kind()),
        })?;

    let mut reader = BufReader::new(file);
    let mut bytes = Vec::new();
    reader
        .read_to_end(&mut bytes)
        .await
        .map_err(|e| IndexingError::Io {
            message: e.to_string(),
            kind: format!("{:?}", e.kind()),
        })?;

    let (text, word_count, char_count) = tokio::task::spawn_blocking(move || {
        let raw_text = String::from_utf8_lossy(&bytes);
        let text = strip_rtf(&raw_text);
        let word_count = text.split_whitespace().count();
        let char_count = text.chars().count();
        (text, word_count, char_count)
    })
    .await
    .map_err(|e| IndexingError::ContentExtraction {
        path: path.display().to_string(),
        reason: format!("RTF extraction task failed: {e}"),
    })?;

    let metadata = ContentMetadata {
        page_count: None,
        word_count,
        char_count,
        language: None,
    };

    Ok(ExtractedContent {
        text,
        mime_type: "application/rtf".to_string(),
        metadata,
        page_ranges: vec![],
        needs_ocr: Vec::new(),
        ocr_pages: Vec::new(),
    })
}

fn strip_rtf(input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '{' | '}' => {
                // Skip group delimiters
            }
            '\\' => {
                match chars.peek() {
                    Some('\\') | Some('{') | Some('}') => {
                        if let Some(escaped) = chars.next() {
                            output.push(escaped);
                        }
                    }
                    Some('\'') => {
                        chars.next();
                        let hex1 = chars.next();
                        let hex2 = chars.next();
                        if let (Some(h1), Some(h2)) = (hex1, hex2) {
                            if let (Some(hi), Some(lo)) = (h1.to_digit(16), h2.to_digit(16)) {
                                let byte = ((hi << 4) | lo) as u8;
                                output.push(byte as char);
                            }
                        }
                    }
                    Some(_) => {
                        // Track control word allocation-free; we only need to
                        // recognize "par" and "line" (at most 4 ASCII letters).
                        let mut word = [0u8; 4];
                        let mut word_len = 0usize;
                        let mut overflow = false;
                        while let Some(&c) = chars.peek() {
                            if c.is_alphabetic() {
                                if c.is_ascii_alphabetic() {
                                    if let Some(slot) = word.get_mut(word_len) {
                                        *slot = c as u8;
                                        word_len += 1;
                                    } else {
                                        overflow = true;
                                    }
                                } else {
                                    overflow = true;
                                }
                                chars.next();
                            } else {
                                break;
                            }
                        }

                        // Optional numeric parameter
                        while let Some(&c) = chars.peek() {
                            if c == '-' || c.is_ascii_digit() {
                                chars.next();
                            } else {
                                break;
                            }
                        }

                        let word = word.get(..word_len);
                        if !overflow && matches!(word, Some(b"par") | Some(b"line")) {
                            output.push('\n');
                        }

                        if matches!(chars.peek(), Some(' ')) {
                            chars.next();
                        }
                    }
                    None => {}
                }
            }
            _ => output.push(ch),
        }
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::NamedTempFile;

    #[tokio::test]
    async fn test_rtf_extraction() {
        let mut temp_file = NamedTempFile::new().unwrap();
        writeln!(
            temp_file,
            "{{\\rtf1\\ansi This is \\b bold\\b0 text.\\par Next line.}}"
        )
        .unwrap();

        let result = extract_rtf(temp_file.path()).await;
        assert!(result.is_ok());
        let content = result.unwrap();
        assert!(content.text.contains("This is"));
        assert!(content.text.contains("bold"));
        assert!(content.text.contains("Next line"));
    }

    #[test]
    fn test_strip_rtf_hex_and_control_words() {
        let out = strip_rtf(r"{\rtf1\ansi Caf\'e9\par Line two\line\longcontrolword123 End}");
        assert_eq!(out, "Caf\u{00e9}\nLine two\nEnd");
    }
}
