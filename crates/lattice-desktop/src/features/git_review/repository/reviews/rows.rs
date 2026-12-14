//! SQL row decoding and shared `SELECT` column lists for reviews, rounds,
//! files, and marks.

use super::{ReviewRecord, SnapshotRecord};
use crate::features::git_review::errors::unreadable;
use crate::features::git_review::repository::records::{comparison_from_json, lens_from_json};
use crate::features::git_review::repository::{
    count, flag, integer, optional_count, optional_integer, optional_text, text,
};
use lattice_core::domain::git_review::{
    BlobId, BlobRef, ChangeKind, ChangeStatus, CommitId, FileChange, FileMode, GeneratedReason,
    HeadKind, LineStats, RepoPath, ReviewId, ReviewState, SnapshotId,
};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::{AppError, Result};
use sqlx::sqlite::SqliteRow;

/// The review's columns under the names `review_from_row` reads, so a review
/// can be read beside a round's own `id` and `review_id`.
macro_rules! review_select {
    () => {
        "SELECT id AS r_id, root AS r_root, title AS r_title, comparison_json AS r_comparison, \
         lens_json AS r_lens_json, state AS r_state, created_at AS r_created_at, \
         updated_at AS r_updated_at \
         FROM git_reviews"
    };
}

macro_rules! snapshot_select {
    () => {
        "SELECT id, review_id, sequence, base_commit, merge_base, head_kind, head_commit, \
         fingerprint, truncated, created_at FROM git_review_snapshots"
    };
}

macro_rules! file_select {
    () => {
        "SELECT path, old_path, status, similarity, old_blob, new_blob, old_mode, new_mode, \
         old_size, new_size, added, removed, binary, generated, whitespace_only \
         FROM git_review_files"
    };
}

pub(super) use file_select;
pub(super) use review_select;
pub(super) use snapshot_select;

pub(super) fn bad_review(error: impl std::fmt::Display) -> AppError {
    unreadable("review", error)
}

pub(super) fn bad_round(error: impl std::fmt::Display) -> AppError {
    unreadable("round", error)
}

pub(super) fn bad_file(error: impl std::fmt::Display) -> AppError {
    unreadable("file", error)
}

pub(super) fn bad_mark(error: impl std::fmt::Display) -> AppError {
    unreadable("mark", error)
}

pub(super) fn review_from_row(row: &SqliteRow) -> Result<ReviewRecord> {
    Ok(ReviewRecord {
        id: ReviewId::parse(&text(row, "r_id")?).map_err(bad_review)?,
        root: optional_text(row, "r_root")?,
        title: text(row, "r_title")?,
        comparison: comparison_from_json(&text(row, "r_comparison")?)?,
        lens: lens_from_json(optional_text(row, "r_lens_json")?.as_deref())?,
        state: ReviewState::parse(&text(row, "r_state")?).map_err(bad_review)?,
        created_at: integer(row, "r_created_at")?,
        updated_at: integer(row, "r_updated_at")?,
    })
}

pub(super) fn snapshot_from_row(row: &SqliteRow) -> Result<SnapshotRecord> {
    let commit = |column: &str| -> Result<Option<CommitId>> {
        optional_text(row, column)?
            .map(|id| CommitId::parse(&id))
            .transpose()
            .map_err(bad_round)
    };
    Ok(SnapshotRecord {
        id: SnapshotId::parse(&text(row, "id")?).map_err(bad_round)?,
        review_id: ReviewId::parse(&text(row, "review_id")?).map_err(bad_round)?,
        sequence: count(row, "sequence")?,
        base_commit: commit("base_commit")?,
        merge_base: commit("merge_base")?,
        head_kind: HeadKind::parse(&text(row, "head_kind")?).map_err(bad_round)?,
        head_commit: commit("head_commit")?,
        fingerprint: text(row, "fingerprint")?,
        truncated: flag(row, "truncated")?,
        created_at: integer(row, "created_at")?,
    })
}

pub(super) fn file_from_row(row: &SqliteRow) -> Result<FileChange> {
    let path = RepoPath::parse(&text(row, "path")?).map_err(bad_file)?;
    let similarity = optional_count(row, "similarity")?
        .map(u8::try_from)
        .transpose()
        .map_err(bad_file)?;
    let status = ChangeStatus::from_kind(
        ChangeKind::parse(&text(row, "status")?).map_err(bad_file)?,
        similarity,
    )
    .map_err(bad_file)?;
    let stats = match (
        optional_count(row, "added")?,
        optional_count(row, "removed")?,
    ) {
        (Some(added), Some(removed)) => Some(LineStats { added, removed }),
        _ => None,
    };
    Ok(FileChange {
        language: language_for(path.as_str()),
        old_path: optional_text(row, "old_path")?
            .map(|old| RepoPath::parse(&old))
            .transpose()
            .map_err(bad_file)?,
        status,
        old: blob_side(row, "old")?,
        new: blob_side(row, "new")?,
        stats,
        whitespace_only: optional_integer(row, "whitespace_only")?.map(|value| value != 0),
        binary: flag(row, "binary")?,
        generated: optional_text(row, "generated")?
            .map(|reason| GeneratedReason::parse(&reason))
            .transpose()
            .map_err(bad_file)?,
        path,
    })
}

/// One side of a file, from its `<side>_blob`, `<side>_mode` and
/// `<side>_size` columns.
fn blob_side(row: &SqliteRow, side: &str) -> Result<Option<BlobRef>> {
    let Some(id) = optional_text(row, &format!("{side}_blob"))? else {
        return Ok(None);
    };
    let mode = optional_text(row, &format!("{side}_mode"))?
        .ok_or_else(|| bad_file(format!("a {side} blob without its mode")))?;
    let size = optional_integer(row, &format!("{side}_size"))?
        .map(u64::try_from)
        .transpose()
        .map_err(bad_file)?;
    Ok(Some(BlobRef {
        id: BlobId::parse(&id).map_err(bad_file)?,
        mode: FileMode::parse_octal(&mode).map_err(bad_file)?,
        size,
    }))
}
