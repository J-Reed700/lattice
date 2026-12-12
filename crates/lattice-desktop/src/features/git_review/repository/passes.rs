//! Queuing a review pass (design §10.9).
//!
//! A review is read by one pass at a time. Whether one is already queued or
//! reading, and the saving of the next, are one unit of work, so asking twice
//! at once (a double click) queues one pass and refuses the other.

use super::db_error;
use lattice_core::domain::git_review::ReviewId;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::{Admitted, JobStore, NewJob};
use lattice_core::shared::Result;

/// Saves `job`, a pass over `review`, unless the review already has one queued
/// or reading. `None` when it has.
pub async fn queue_pass(
    db: &Database,
    review: &ReviewId,
    job: &NewJob,
) -> Result<Option<Admitted>> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("queue the review"))?;
    let reading = JobStore::list_summaries_for_subject_in(&mut tx, &job.kind, review.as_str())
        .await?
        .iter()
        .any(|saved| !saved.status.is_finished());
    if reading {
        return Ok(None);
    }
    let admitted = JobStore::submit_in(&mut tx, job).await?;
    tx.commit().await.map_err(db_error("queue the review"))?;
    Ok(Some(admitted))
}
