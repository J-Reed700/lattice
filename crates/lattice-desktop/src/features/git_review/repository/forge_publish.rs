//! What publishing needs beside the comments' own states (design §11.7,
//! §11.9): the submission that has not finished.
//!
//! A comment's progress (`pending`, `published`, `failed`, and the host's id
//! for it) is the comment's own and is written through `edit`, by the
//! domain's rules. What belongs to the review as a whole is here: the value
//! that tells the host a retry is the same submission, and the id the host
//! gave the summary, so a retry never sends a second review.

use super::db_error;
use super::forge_records::{pending_review_to_json, PendingReview};
use lattice_core::domain::git_review::ReviewId;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};

/// Remembers the unfinished submission of `review`.
pub async fn save_pending_review(
    db: &Database,
    review: &ReviewId,
    pending: &PendingReview,
) -> Result<()> {
    let json = pending_review_to_json(pending)?;
    write(db, review, Some(json.as_str())).await
}

/// Forgets it: the review was sent, or the person gave it up.
pub async fn clear_pending_review(db: &Database, review: &ReviewId) -> Result<()> {
    write(db, review, None).await
}

async fn write(db: &Database, review: &ReviewId, json: Option<&str>) -> Result<()> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("keep the unfinished review"))?;
    let result = sqlx::query(
        "UPDATE git_review_change_requests SET pending_review_json = ? WHERE review_id = ?",
    )
    .bind(json)
    .bind(review.as_str())
    .execute(&mut *tx)
    .await
    .map_err(db_error("keep the unfinished review"))?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "This review isn't linked to a pull or merge request.".to_owned(),
        ));
    }
    tx.commit()
        .await
        .map_err(db_error("keep the unfinished review"))
}
