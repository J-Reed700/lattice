//! What publishing needs beside the comments' own states (design §11.7,
//! §11.9): the submission that has not finished.
//!
//! A comment's progress (`pending`, `published`, `failed`, and the host's id
//! for it) is the comment's own and is written through `edit`, by the
//! domain's rules. What belongs to the review as a whole is here: the value
//! that tells the host a retry is the same submission, and the id the host
//! gave the summary, so a retry never sends a second review.

use super::db_error;
use super::discussions::{edit_in, Editing, Select};
use super::forge_records::{pending_review_to_json, PendingReview};
use lattice_core::domain::git_review::{Discussion, ReviewId};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};

/// Remembers the unfinished submission of `review`.
pub async fn save_pending_review(
    db: &Database,
    review: &ReviewId,
    pending: &PendingReview,
) -> Result<()> {
    let json = pending_review_to_json(pending)?;
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("keep the unfinished review"))?;
    write_in(&mut tx, review, Some(json.as_str())).await?;
    tx.commit()
        .await
        .map_err(db_error("keep the unfinished review"))
}

/// The review was sent: writes what `change` does to the discussions
/// `select` names (the comments are published) and forgets the unfinished
/// submission, as one unit of work. A review whose comments are published
/// while its submission is still remembered would be continued, not begun,
/// the next time; one forgotten with its comments still pending would send
/// them twice.
pub async fn finish_submission(
    db: &Database,
    review: &ReviewId,
    select: Select<'_>,
    now: i64,
    change: impl FnOnce(&mut Editing) -> Result<()>,
) -> Result<Vec<Discussion>> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("finish the review"))?;
    let kept = edit_in(&mut tx, select, now, change).await?;
    write_in(&mut tx, review, None).await?;
    tx.commit().await.map_err(db_error("finish the review"))?;
    Ok(kept)
}

async fn write_in(tx: &mut WriteTx, review: &ReviewId, json: Option<&str>) -> Result<()> {
    let result = sqlx::query(
        "UPDATE git_review_change_requests SET pending_review_json = ? WHERE review_id = ?",
    )
    .bind(json)
    .bind(review.as_str())
    .execute(&mut **tx)
    .await
    .map_err(db_error("keep the unfinished review"))?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "This review isn't linked to a pull or merge request.".to_owned(),
        ));
    }
    Ok(())
}
