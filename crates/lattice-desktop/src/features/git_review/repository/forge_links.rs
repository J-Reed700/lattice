//! A review's link to its change request, and the rounds read through the
//! code host (design §11.4, §11.9).
//!
//! The link row holds the request as last read and what a sync sends back to
//! learn whether anything changed. Making a linked review, and appending a
//! round to one, write the link in the same unit of work as the round: a
//! crash never leaves a review of a pull request that is not linked to it,
//! or a link that describes another round than the latest.

use super::discussions;
use super::forge_records::{
    change_request_from_json, change_request_to_json, validators_from_json, validators_to_json,
    PendingReview, StoredValidators,
};
use super::reviews::{
    ensure_next_round_in, insert_files_in, insert_review_in, insert_snapshot_in, touch_review_in,
    ReviewRecord, SnapshotAppend, SnapshotRecord,
};
use super::{db_error, optional_text, text};
use crate::features::git_review::errors::unreadable;
use lattice_core::application::ports::forge::ChangeRequest;
use lattice_core::domain::git_review::{ChangeRequestRef, FileChange, ReviewId};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};

/// Where a round's files were read from (`git_review_snapshots.source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotSource {
    /// The repository on disk.
    Local,
    /// The code host's API.
    Forge,
}

impl SnapshotSource {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Forge => "forge",
        }
    }

    fn parse(value: &str) -> Result<Self> {
        match value {
            "local" => Ok(Self::Local),
            "forge" => Ok(Self::Forge),
            other => Err(unreadable("round source", other)),
        }
    }
}

/// What a review's link to its change request holds. Which request it is and
/// which review, are the review's comparison and the row's key; when the
/// host last answered is kept (`synced_at`) for whoever looks at the table.
#[derive(Debug, Clone, PartialEq)]
pub struct LinkRecord {
    /// The request as it was when last read.
    pub last_seen: ChangeRequest,
    pub validators: StoredValidators,
    /// A submission that did not finish (design §11.7).
    pub pending: Option<PendingReview>,
}

/// What a write of the link keeps: the request, what to send back next time
/// and when the host last answered.
#[derive(Debug, Clone, Copy)]
pub struct LinkState<'a> {
    pub last_seen: &'a ChangeRequest,
    pub validators: &'a StoredValidators,
    pub synced_at: i64,
}

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to save the review: {error}"))
}

/// The link of `review`, whose comparison names `cr`. `None` when the review
/// has no link row.
pub async fn link(
    db: &Database,
    review: &ReviewId,
    cr: &ChangeRequestRef,
) -> Result<Option<LinkRecord>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's change request"))?;
    let row = sqlx::query(
        "SELECT last_seen_json, validators_json, pending_review_json
         FROM git_review_change_requests WHERE review_id = ?",
    )
    .bind(review.as_str())
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the review's change request"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's change request"))?;
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(LinkRecord {
        last_seen: change_request_from_json(&text(&row, "last_seen_json")?, cr)?,
        validators: validators_from_json(&text(&row, "validators_json")?)?,
        pending: optional_text(&row, "pending_review_json")?
            .map(|json| super::forge_records::pending_review_from_json(&json))
            .transpose()?,
    }))
}

/// The review of `cr`, if one was made. A project's path is read without
/// regard to case, as the hosts read it.
pub async fn review_of(db: &Database, cr: &ChangeRequestRef) -> Result<Option<ReviewId>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's change request"))?;
    let found: Option<String> = sqlx::query_scalar(
        "SELECT review_id FROM git_review_change_requests
         WHERE host = ? AND project = ? AND number = ?",
    )
    .bind(cr.host.as_str())
    .bind(cr.project.key())
    .bind(i64::try_from(cr.number).unwrap_or(i64::MAX))
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the review's change request"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's change request"))?;
    found
        .map(|id| ReviewId::parse(&id).map_err(|error| unreadable("review", error)))
        .transpose()
}

/// Where the review's latest round was read from.
pub async fn latest_source(db: &Database, review: &ReviewId) -> Result<SnapshotSource> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's latest round"))?;
    let source: Option<String> = sqlx::query_scalar(
        "SELECT source FROM git_review_snapshots WHERE review_id = ? ORDER BY sequence DESC LIMIT 1",
    )
    .bind(review.as_str())
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the review's latest round"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's latest round"))?;
    source
        .as_deref()
        .map(SnapshotSource::parse)
        .transpose()
        .map(|source| source.unwrap_or(SnapshotSource::Local))
}

/// Makes a review of a change request: the review, its first round (read
/// from `source`), the round's files and the link, in one unit of work.
/// Refused with a conflict when another review of the same change request
/// exists.
pub async fn create_linked_review(
    db: &Database,
    review: &ReviewRecord,
    snapshot: &SnapshotRecord,
    source: SnapshotSource,
    files: &[FileChange],
    cr: &ChangeRequestRef,
    state: &LinkState<'_>,
) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    if exists_in(&mut tx, cr).await? {
        return Err(AppError::Conflict(
            "This change request is already being reviewed.".to_owned(),
        ));
    }
    insert_review_in(&mut tx, review).await?;
    insert_snapshot_in(&mut tx, snapshot).await?;
    set_source_in(&mut tx, snapshot, source).await?;
    insert_files_in(&mut tx, &snapshot.id, files).await?;
    insert_link_in(&mut tx, &review.id, cr, state).await?;
    tx.commit().await.map_err(save_error)
}

/// Appends a round to a linked review: everything
/// [`super::reviews::append_snapshot`] writes, with the round's source and
/// the link's new state, in one unit of work.
pub async fn append_linked_snapshot(
    db: &Database,
    append: &SnapshotAppend<'_>,
    source: SnapshotSource,
    state: &LinkState<'_>,
) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    ensure_next_round_in(&mut tx, append.review, append.snapshot.sequence).await?;
    discussions::ensure_unchanged_in(&mut tx, append.review, append.discussions_read).await?;
    insert_snapshot_in(&mut tx, append.snapshot).await?;
    set_source_in(&mut tx, append.snapshot, source).await?;
    insert_files_in(&mut tx, &append.snapshot.id, append.files).await?;
    for update in append.anchors {
        discussions::update_anchor_in(&mut tx, update).await?;
    }
    touch_review_in(
        &mut tx,
        append.review,
        append.comparison,
        append.root,
        append.title,
        append.now,
    )
    .await?;
    update_link_in(&mut tx, append.review, state).await?;
    tx.commit().await.map_err(save_error)
}

/// Keeps what a sync learned of the request when no round is made.
pub async fn save_state(db: &Database, review: &ReviewId, state: &LinkState<'_>) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    update_link_in(&mut tx, review, state).await?;
    tx.commit().await.map_err(save_error)
}

/// Notes that the host answered at `at` and had nothing new.
pub async fn touch_synced(db: &Database, review: &ReviewId, at: i64) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    sqlx::query("UPDATE git_review_change_requests SET synced_at = ? WHERE review_id = ?")
        .bind(at)
        .bind(review.as_str())
        .execute(&mut *tx)
        .await
        .map_err(save_error)?;
    tx.commit().await.map_err(save_error)
}

/// Gives a review that was made without a folder the folder of a clone, once
/// there is one. A review that has a folder keeps it.
///
/// The chats bound to the review were made without a folder too, and the
/// folder's tools and code tangents follow a chat's own folder, so they get
/// it in the same unit of work: a chat the person already pointed at a folder
/// keeps that one.
pub async fn attach_root(db: &Database, review: &ReviewId, root: &str, now: i64) -> Result<bool> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let result = sqlx::query(
        "UPDATE git_reviews SET root = ?, updated_at = MAX(updated_at, ?)
         WHERE id = ? AND root IS NULL",
    )
    .bind(root)
    .bind(now)
    .bind(review.as_str())
    .execute(&mut *tx)
    .await
    .map_err(save_error)?;
    let attached = result.rows_affected() > 0;
    if attached {
        sqlx::query(
            "UPDATE conversations SET explorer_root = ?
             WHERE review_id = ? AND explorer_root IS NULL",
        )
        .bind(root)
        .bind(review.as_str())
        .execute(&mut *tx)
        .await
        .map_err(save_error)?;
    }
    tx.commit().await.map_err(save_error)?;
    Ok(attached)
}

async fn exists_in(tx: &mut WriteTx, cr: &ChangeRequestRef) -> Result<bool> {
    let found: Option<String> = sqlx::query_scalar(
        "SELECT review_id FROM git_review_change_requests
         WHERE host = ? AND project = ? AND number = ?",
    )
    .bind(cr.host.as_str())
    .bind(cr.project.key())
    .bind(i64::try_from(cr.number).unwrap_or(i64::MAX))
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("read the review's change request"))?;
    Ok(found.is_some())
}

async fn set_source_in(
    tx: &mut WriteTx,
    snapshot: &SnapshotRecord,
    source: SnapshotSource,
) -> Result<()> {
    sqlx::query("UPDATE git_review_snapshots SET source = ? WHERE id = ?")
        .bind(source.as_str())
        .bind(snapshot.id.as_str())
        .execute(&mut **tx)
        .await
        .map(|_| ())
        .map_err(save_error)
}

async fn insert_link_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    cr: &ChangeRequestRef,
    state: &LinkState<'_>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO git_review_change_requests
            (review_id, host, project, number, last_seen_json, validators_json, synced_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(review.as_str())
    .bind(cr.host.as_str())
    .bind(cr.project.key())
    .bind(i64::try_from(cr.number).unwrap_or(i64::MAX))
    .bind(change_request_to_json(state.last_seen)?)
    .bind(validators_to_json(state.validators)?)
    .bind(state.synced_at)
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(save_error)
}

pub(super) async fn update_link_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    state: &LinkState<'_>,
) -> Result<()> {
    let result = sqlx::query(
        "UPDATE git_review_change_requests
         SET last_seen_json = ?, validators_json = ?, synced_at = ?
         WHERE review_id = ?",
    )
    .bind(change_request_to_json(state.last_seen)?)
    .bind(validators_to_json(state.validators)?)
    .bind(state.synced_at)
    .bind(review.as_str())
    .execute(&mut **tx)
    .await
    .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(AppError::NotFound(
            "This review isn't linked to a pull or merge request.".to_owned(),
        ));
    }
    Ok(())
}

/// Everyone who wrote a comment the review imported, once each, so the page
/// can be given their pictures.
pub async fn comment_authors(
    db: &Database,
    review: &ReviewId,
) -> Result<Vec<lattice_core::domain::git_review::ForgeAuthor>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read who wrote the review's comments"))?;
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT c.forge_author_json
         FROM git_review_comments c
         JOIN git_review_discussions d ON d.id = c.discussion_id
         WHERE d.review_id = ? AND c.forge_author_json IS NOT NULL",
    )
    .bind(review.as_str())
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read who wrote the review's comments"))?;
    read.commit()
        .await
        .map_err(db_error("read who wrote the review's comments"))?;
    rows.iter()
        .map(|json| super::forge_records::forge_author_from_json(json))
        .collect()
}
