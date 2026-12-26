//! Non-colliding sibling paths inside a content-addressed blob directory.
//!
//! A private chat attachment (`documents.owner_conversation_id IS NOT NULL`)
//! and a Library / Hub document (`owner_conversation_id IS NULL`) can share the
//! exact same SHA-256 content hash while remaining isolated rows under
//! `documents.file_path UNIQUE`. Materializing a hardlinked (or copied) sibling
//! inside the same `{library_root}/{sha256}/` directory keeps both rows
//! independently readable, preserves file extensions, keeps the blob owned by
//! `ContentAddressedStorage`, and lets `LibraryGc` continue reference-counting
//! by `checksum`.

use crate::shared::error::{AppError, Result};
use std::path::{Path, PathBuf};
use tokio::fs;

/// POSIX `NAME_MAX` filesystem limit for a single path component.
const MAX_FILENAME_BYTES: usize = 255;

/// Upper bound on the sanitized discriminator prefix so the original filename
/// and extension still have ample room within [`MAX_FILENAME_BYTES`].
const MAX_DISCRIMINATOR_BYTES: usize = 64;

/// Computes a deterministic, single-segment sibling path inside the same
/// directory as `existing_path` that preserves the original file extension and
/// stays within POSIX `NAME_MAX` (255 bytes).
pub fn sibling_cas_path(existing_path: &Path, discriminator: &str, filename: &str) -> PathBuf {
    let parent = existing_path.parent().unwrap_or_else(|| Path::new(""));
    let safe_disc = sanitize_discriminator(discriminator);
    let fallback_name = existing_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("blob");
    let safe_name = sanitize_single_segment(filename)
        .or_else(|| sanitize_single_segment(fallback_name))
        .unwrap_or_else(|| "blob".to_owned());

    let prefix = format!("{safe_disc}_");
    let alias_name = bounded_alias_name(&prefix, &safe_name);
    parent.join(alias_name)
}

/// Materializes `alias_path` from `source_path` using a hard link when
/// supported, falling back to an atomic copy-and-rename.
///
/// Returns `Ok(true)` only when this call newly created `alias_path` on disk.
/// If `source_path` does not exist on disk (e.g., synthetic database-only unit
/// tests) or `alias_path` already exists, this is a no-op returning `Ok(false)`.
pub async fn materialize_cas_alias(source_path: &Path, alias_path: &Path) -> Result<bool> {
    if alias_path == source_path {
        return Ok(false);
    }
    if fs::try_exists(alias_path).await.unwrap_or(false) {
        return Ok(false);
    }
    if !fs::try_exists(source_path).await.unwrap_or(false) {
        return Ok(false);
    }

    match fs::hard_link(source_path, alias_path).await {
        Ok(()) => return Ok(true),
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => return Ok(false),
        Err(_) => {}
    }

    let Some(parent) = alias_path.parent() else {
        return Err(AppError::FileStorage(format!(
            "CAS alias path has no parent directory: {}",
            alias_path.display()
        )));
    };
    let tmp_path = parent.join(format!(".tmp-alias-{}", uuid::Uuid::new_v4()));
    let copy_result = async {
        fs::copy(source_path, &tmp_path).await.map_err(|err| {
            AppError::FileStorage(format!("Failed to copy CAS alias file: {err}"))
        })?;
        let staged = fs::OpenOptions::new()
            .write(true)
            .open(&tmp_path)
            .await
            .map_err(|err| {
                AppError::FileStorage(format!("Failed to open staged CAS alias file: {err}"))
            })?;
        staged.sync_all().await.map_err(|err| {
            AppError::FileStorage(format!("Failed to fsync staged CAS alias file: {err}"))
        })?;
        drop(staged);
        match fs::rename(&tmp_path, alias_path).await {
            Ok(()) => Ok(true),
            Err(err) if fs::try_exists(alias_path).await.unwrap_or(false) => {
                let _ = fs::remove_file(&tmp_path).await;
                tracing::debug!(
                    %err,
                    path = %alias_path.display(),
                    "CAS alias already materialized concurrently"
                );
                Ok(false)
            }
            Err(err) => Err(AppError::FileStorage(format!(
                "Failed to commit CAS alias file: {err}"
            ))),
        }
    }
    .await;

    if copy_result.is_err() {
        let _ = fs::remove_file(&tmp_path).await;
    }
    copy_result
}

fn sanitize_discriminator(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(MAX_DISCRIMINATOR_BYTES));
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
            if out.len() >= MAX_DISCRIMINATOR_BYTES {
                break;
            }
            out.push(ch);
        }
    }
    if out.is_empty() {
        "entry".to_owned()
    } else {
        out
    }
}

fn sanitize_single_segment(raw: &str) -> Option<String> {
    let candidate = Path::new(raw).file_name()?.to_str()?.trim();
    if candidate.is_empty() || candidate == "." || candidate == ".." {
        return None;
    }
    let cleaned: String = candidate
        .chars()
        .filter(|ch| !matches!(ch, '/' | '\\') && !ch.is_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn bounded_alias_name(prefix: &str, filename: &str) -> String {
    if prefix.len() + filename.len() <= MAX_FILENAME_BYTES {
        return format!("{prefix}{filename}");
    }
    let remaining = MAX_FILENAME_BYTES.saturating_sub(prefix.len());
    let path = Path::new(filename);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() + 1 < remaining);

    match ext {
        Some(ext) => {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("blob");
            let max_stem = remaining.saturating_sub(ext.len() + 1);
            let truncated = truncate_utf8_bytes(stem, max_stem);
            if truncated.is_empty() {
                format!("{prefix}f.{ext}")
            } else {
                format!("{prefix}{truncated}.{ext}")
            }
        }
        None => {
            let truncated = truncate_utf8_bytes(filename, remaining);
            format!("{prefix}{truncated}")
        }
    }
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    input.get(..end).unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sibling_cas_path_preserves_extension_and_parent() {
        let existing = Path::new("/library/abcdef/secret.pdf");
        let alias = sibling_cas_path(existing, "doc-123", "public_report.pdf");
        assert_eq!(alias.parent(), Some(Path::new("/library/abcdef")));
        assert_eq!(
            alias.file_name().and_then(|n| n.to_str()),
            Some("doc-123_public_report.pdf")
        );
        assert_eq!(alias.extension().and_then(|e| e.to_str()), Some("pdf"));
    }

    #[test]
    fn sibling_cas_path_respects_posix_name_max_while_preserving_extension() {
        let long_name = format!("{}.markdown", "é".repeat(140));
        let existing = Path::new("/library/abcdef/orig.markdown");
        let alias = sibling_cas_path(existing, "550e8400-e29b-41d4-a716-446655440000", &long_name);
        let file_name = alias.file_name().and_then(|n| n.to_str()).unwrap();
        assert!(file_name.len() <= MAX_FILENAME_BYTES);
        assert!(file_name.ends_with(".markdown"));
    }

    #[tokio::test]
    async fn materialize_cas_alias_creates_readable_sibling_with_identical_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("secret.txt");
        tokio::fs::write(&source, b"shared payload").await.unwrap();

        let alias = sibling_cas_path(&source, "lib-doc-1", "library.txt");
        assert!(materialize_cas_alias(&source, &alias).await.unwrap());

        assert_ne!(alias, source);
        assert_eq!(tokio::fs::read(&alias).await.unwrap(), b"shared payload");
        // Idempotent when called again and reports `false` when already present.
        assert!(!materialize_cas_alias(&source, &alias).await.unwrap());
    }
}
