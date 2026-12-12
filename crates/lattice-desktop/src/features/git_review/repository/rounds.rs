//! A round looked up by its number, for the comparison of two rounds
//! (design §4.3, §9.2 `git_review_interdiff`).
//!
//! The review's other queries find a round by its id or take the latest. A
//! person asks for "round 2", so this reads what an earlier round recorded
//! about itself: its head, and the fingerprint that says where its two sides
//! were (commits, the staged files or the files on disk).

use super::{db_error, optional_text, text};
use crate::features::git_review::errors::unreadable;
use lattice_core::domain::git_review::{CommitId, GitReviewError, HeadKind, ReviewId, SnapshotId};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::Result;

/// What a round recorded about its head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundHead {
    pub snapshot: SnapshotId,
    pub head_kind: HeadKind,
    /// The commit a `commit` head is. For an index or on-disk head, the one
    /// `HEAD` was at (`None` when unborn).
    pub head_commit: Option<CommitId>,
    /// What the round resolved to, encoded by the feature (`fingerprint.rs`).
    pub fingerprint: String,
}

/// The head of round `sequence` of the review; `None` when it has no such
/// round.
pub async fn round_head(
    db: &Database,
    review: &ReviewId,
    sequence: u32,
) -> Result<Option<RoundHead>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's round"))?;
    let row = sqlx::query(
        "SELECT id, head_kind, head_commit, fingerprint FROM git_review_snapshots
         WHERE review_id = ? AND sequence = ?",
    )
    .bind(review.as_str())
    .bind(i64::from(sequence))
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the review's round"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's round"))?;
    row.as_ref()
        .map(|row| -> Result<RoundHead> {
            let bad = |error: GitReviewError| unreadable("round", error);
            Ok(RoundHead {
                snapshot: SnapshotId::parse(&text(row, "id")?).map_err(bad)?,
                head_kind: HeadKind::parse(&text(row, "head_kind")?).map_err(bad)?,
                head_commit: optional_text(row, "head_commit")?
                    .map(|commit| CommitId::parse(&commit))
                    .transpose()
                    .map_err(bad)?,
                fingerprint: text(row, "fingerprint")?,
            })
        })
        .transpose()
}
