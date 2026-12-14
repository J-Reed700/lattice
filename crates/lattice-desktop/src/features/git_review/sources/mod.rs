//! Non-Git review sources: single documents, two-document comparisons, and
//! Git-less folder reviews (baseline snapshots and two-folder comparisons).
//!
//! These modules are completely orthogonal to `session.rs` (Git). Every text
//! payload is hashed with SHA-256 into a 64-hex-character [`BlobId`] and stored
//! in `git_review_kept_blobs`, allowing diffs, interdiffs, discussions,
//! re-anchoring, chat tools, and AI review passes to operate uniformly without
//! a Git repository.

mod document;
mod folder;
mod spool;

pub use spool::{BlobSink, BlobSpoolFile, CapturedBlobs};

use crate::features::git_review::fingerprint::Sources;
use crate::features::git_review::kept::KeptTexts;
use lattice_core::application::ports::git_repository::TreeSource;
use lattice_core::application::ports::review_document::ReviewDocumentPort;
use lattice_core::application::ports::text_diff::TextDiffPort;
use lattice_core::domain::git_review::{
    BlobId, ComparisonSpec, DiffOptions, FileChange, HeadKind, LineStats, RepoPath, ReviewId,
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

/// Physical memory guard for a single file read during a folder review (16 MiB).
///
/// Mirrors the desktop editor and `LatticeReviewDocumentAdapter` OOM bound so a
/// single multi-gigabyte binary or archive in a reviewed folder cannot exhaust
/// RAM. Files exceeding this bound are marked `binary: true` and skipped from
/// in-memory text extraction rather than imposing an arbitrary file-count cap.
pub const MAX_FOLDER_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// What capturing a non-Git review source produces for a round.
pub struct NonGitCapture {
    /// Canonical folder root for folder reviews, or `None` for standalone
    /// document reviews.
    pub root: Option<String>,
    pub files: Vec<FileChange>,
    /// Remaining in-memory blobs plus any overflow batches spooled to disk.
    pub blobs: CapturedBlobs,
    /// Deterministic source fingerprint stored in `git_review_snapshots.fingerprint`.
    pub fingerprint: String,
    pub head_kind: HeadKind,
    pub truncated: bool,
}

/// Synthetic [`Sources`] used when serving non-Git rounds through
/// [`crate::features::git_review::session::ReviewSession::kept_only`] and
/// [`crate::features::git_review::reanchor::reanchor_discussions`].
pub fn non_git_sources() -> Sources {
    Sources {
        base: TreeSource::Worktree { untracked: false },
        head: TreeSource::Worktree { untracked: false },
    }
}

/// Baseline metadata from Round 1 plus the paths that currently carry
/// discussions, used when refreshing a [`ComparisonSpec::FolderBaseline`]
/// review. Individual baseline texts are loaded on demand from `db` by blob id
/// while streaming so a large folder never bulk-loads all baseline blobs into
/// RAM.
pub struct FolderBaselineInput<'a> {
    pub files: &'a [FileChange],
    pub discussed_paths: &'a HashSet<RepoPath>,
    pub db: &'a Database,
    pub review_id: &'a ReviewId,
}

/// Captures a non-Git [`ComparisonSpec`] into files, streamed kept blobs, and a
/// deterministic fingerprint.
///
/// For [`ComparisonSpec::FolderBaseline`], `previous_baseline` is `None` on
/// Round 1 (snapshotting every file as `Added`) and `Some(...)` on refreshes
/// (diffing current disk state against the baseline while preserving untouched
/// files that still carry discussions).
///
/// Extracted file texts are flushed through `sink` in bounded batches so peak
/// RAM and per-transaction SQLite WAL growth stay bounded regardless of total
/// folder size, while every file under [`MAX_FOLDER_FILE_BYTES`] still receives
/// deterministic extraction and retained baseline text.
pub async fn capture_non_git(
    spec: &ComparisonSpec,
    documents: &dyn ReviewDocumentPort,
    diff: &dyn TextDiffPort,
    previous_baseline: Option<FolderBaselineInput<'_>>,
    sink: BlobSink<'_>,
) -> Result<NonGitCapture> {
    match spec {
        ComparisonSpec::Document { head } => document::capture_single(head, documents, diff).await,
        ComparisonSpec::DocumentComparison { base, head } => {
            document::capture_comparison(base, head, documents, diff).await
        }
        ComparisonSpec::FolderBaseline { root } => {
            folder::capture_baseline(root, documents, diff, previous_baseline, sink).await
        }
        ComparisonSpec::FolderComparison {
            base_root,
            head_root,
        } => folder::capture_comparison(base_root, head_root, documents, diff, sink).await,
        _ => Err(AppError::InternalError(
            "capture_non_git was called with a Git comparison.".to_owned(),
        )),
    }
}

/// Resolves `root/rel_path` strictly inside canonicalized `root` before reading,
/// preventing a swapped symlink from escaping the folder root during fallback
/// blob hydration.
async fn read_contained_folder_file(
    documents: &dyn ReviewDocumentPort,
    root: &str,
    rel_path: &str,
) -> Result<lattice_core::application::ports::review_document::ReviewDocumentContent> {
    let canonical_root =
        tokio::fs::canonicalize(root)
            .await
            .map_err(|error| AppError::FileRead {
                path: root.to_owned(),
                reason: error.to_string(),
            })?;
    let joined = canonical_root.join(rel_path);
    let canonical_target =
        tokio::fs::canonicalize(&joined)
            .await
            .map_err(|error| AppError::FileRead {
                path: rel_path.to_owned(),
                reason: error.to_string(),
            })?;
    if !canonical_target.starts_with(&canonical_root) {
        return Err(AppError::InvalidInput(format!(
            "Refused to read `{rel_path}` because it resolves outside the reviewed folder."
        )));
    }
    documents.read_disk_file(&canonical_target).await
}

/// Attempts to repopulate any missing non-binary text blob for a non-Git file
/// by re-reading its source through [`ReviewDocumentPort`] and accepting the
/// result only when its SHA-256 hash still matches the recorded [`BlobId`].
pub async fn fallback_kept_texts(
    spec: &ComparisonSpec,
    file: &FileChange,
    documents: &dyn ReviewDocumentPort,
    kept: &mut KeptTexts,
) {
    if file.binary {
        return;
    }
    let check_source = |source_doc: Result<
        lattice_core::application::ports::review_document::ReviewDocumentContent,
    >,
                        expected: &BlobId,
                        kept: &mut KeptTexts| {
        if let Ok(doc) = source_doc {
            if !doc.binary {
                if let Ok(actual) = hash_bytes(doc.text.as_bytes()) {
                    if &actual == expected {
                        kept.insert(expected.clone(), doc.text);
                    }
                }
            }
        }
    };

    match spec {
        ComparisonSpec::Document { head } => {
            if let Some(new_blob) = &file.new {
                if kept.text(&new_blob.id).is_none() {
                    check_source(documents.read_source(head).await, &new_blob.id, kept);
                }
            }
        }
        ComparisonSpec::DocumentComparison { base, head } => {
            if let Some(old_blob) = &file.old {
                if kept.text(&old_blob.id).is_none() {
                    check_source(documents.read_source(base).await, &old_blob.id, kept);
                }
            }
            if let Some(new_blob) = &file.new {
                if kept.text(&new_blob.id).is_none() {
                    check_source(documents.read_source(head).await, &new_blob.id, kept);
                }
            }
        }
        ComparisonSpec::FolderBaseline { root } => {
            if let Some(new_blob) = &file.new {
                if kept.text(&new_blob.id).is_none() {
                    check_source(
                        read_contained_folder_file(documents, root, file.path.as_str()).await,
                        &new_blob.id,
                        kept,
                    );
                }
            }
        }
        ComparisonSpec::FolderComparison {
            base_root,
            head_root,
        } => {
            if let Some(old_blob) = &file.old {
                if kept.text(&old_blob.id).is_none() {
                    check_source(
                        read_contained_folder_file(documents, base_root, file.path.as_str()).await,
                        &old_blob.id,
                        kept,
                    );
                }
            }
            if let Some(new_blob) = &file.new {
                if kept.text(&new_blob.id).is_none() {
                    check_source(
                        read_contained_folder_file(documents, head_root, file.path.as_str()).await,
                        &new_blob.id,
                        kept,
                    );
                }
            }
        }
        _ => {}
    }
}

/// Computes the 64-character lowercase SHA-256 hex [`BlobId`] for `bytes`.
pub(super) fn hash_bytes(bytes: &[u8]) -> Result<BlobId> {
    let digest = hex::encode(Sha256::digest(bytes));
    BlobId::parse(&digest).map_err(|error| {
        AppError::InternalError(format!("SHA-256 digest was not a valid BlobId: {error}"))
    })
}

/// Computes exact line stats and whitespace-only flag via [`TextDiffPort`].
pub(super) fn measure_text(
    diff: &dyn TextDiffPort,
    old: Option<&str>,
    new: Option<&str>,
    binary: bool,
) -> (Option<LineStats>, Option<bool>) {
    if binary {
        return (None, None);
    }
    let old_text = old.unwrap_or("");
    let new_text = new.unwrap_or("");
    let text_diff = diff.diff(old_text, new_text, &DiffOptions::default());
    let whitespace_only = if text_diff.changes.is_empty() {
        old_text != new_text
    } else {
        text_diff.whitespace_only
    };
    (
        Some(LineStats {
            added: text_diff.added,
            removed: text_diff.removed,
        }),
        Some(whitespace_only),
    )
}

/// Converts a document title or filename into a valid relative [`RepoPath`].
pub(super) fn sanitize_display_path(raw: &str) -> Result<RepoPath> {
    let normalized: String = raw
        .chars()
        .map(|c| {
            if c == '\0' || c.is_control() {
                ' '
            } else if c == '\\' {
                '/'
            } else {
                c
            }
        })
        .collect();

    let mut segments: Vec<String> = Vec::new();
    for part in normalized.split('/') {
        let trimmed = part.trim();
        if trimmed.is_empty() || trimmed == "." {
            continue;
        }
        let safe = if trimmed == ".." || trimmed.chars().all(|c| c == '.' || c == ' ') {
            "_".to_owned()
        } else {
            trimmed.to_owned()
        };
        segments.push(safe);
    }

    if let Some(first) = segments.first_mut() {
        let mut chars = first.chars();
        if matches!((chars.next(), chars.next()), (Some(letter), Some(':')) if letter.is_ascii_alphabetic())
        {
            *first = first.replacen(':', "_", 1);
        }
    }

    let candidate = if segments.is_empty() {
        "document.txt".to_owned()
    } else {
        segments.join("/")
    };

    match RepoPath::parse(&candidate) {
        Ok(path) => Ok(path),
        Err(_) => RepoPath::parse("document.txt").map_err(|error| {
            AppError::InternalError(format!("Fallback review path was rejected: {error}"))
        }),
    }
}
