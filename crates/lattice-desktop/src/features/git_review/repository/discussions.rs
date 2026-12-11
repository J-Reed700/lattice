//! The part of a review's discussions that a refresh needs: every anchor and
//! its status to move, the anchors written back with the new round, and the
//! per-file counts the file list shows.
//!
//! Adding, editing and resolving discussions comes with the discussions
//! themselves; the table is already part of the schema.

use super::records::{anchor_from_json, anchor_to_json};
use super::{count, db_error, text};
use crate::features::git_review::errors::unreadable;
use lattice_core::domain::git_review::{Anchor, AnchorStatus, DiscussionId, ReviewId};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use sqlx::SqliteConnection;
use std::collections::{HashMap, HashSet};

/// A discussion's anchor as stored and whether it still holds.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredDiscussion {
    pub id: DiscussionId,
    pub anchor: Anchor,
    pub status: AnchorStatus,
}

/// Where a refresh moved a discussion's anchor, and the status that went
/// with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnchorUpdate {
    pub discussion: DiscussionId,
    pub anchor: Anchor,
    pub status: AnchorStatus,
}

/// How many discussions a file holds, and how many of those are open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DiscussionCount {
    pub total: u32,
    pub open: u32,
}

/// Every discussion of the review with its anchor and anchor status.
pub async fn review_discussions(db: &Database, review: &ReviewId) -> Result<Vec<StoredDiscussion>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's discussions"))?;
    let rows = sqlx::query(
        "SELECT id, anchor_json, anchor_status FROM git_review_discussions
         WHERE review_id = ? ORDER BY created_at, id",
    )
    .bind(review.as_str())
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read the review's discussions"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's discussions"))?;
    rows.iter()
        .map(|row| -> Result<StoredDiscussion> {
            Ok(StoredDiscussion {
                id: DiscussionId::parse(&text(row, "id")?)
                    .map_err(|error| unreadable("discussion", error))?,
                anchor: anchor_from_json(&text(row, "anchor_json")?)?,
                status: AnchorStatus::parse(&text(row, "anchor_status")?)
                    .map_err(|error| unreadable("discussion", error))?,
            })
        })
        .collect()
}

/// Discussions per path over the whole review.
pub(super) async fn counts_in(
    conn: &mut SqliteConnection,
    review: &ReviewId,
) -> Result<HashMap<String, DiscussionCount>> {
    sqlx::query(
        "SELECT path, COUNT(*) AS total, COALESCE(SUM(state = 'open'), 0) AS open
         FROM git_review_discussions WHERE review_id = ? GROUP BY path",
    )
    .bind(review.as_str())
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("count the review's discussions"))?
    .iter()
    .map(|row| -> Result<(String, DiscussionCount)> {
        Ok((
            text(row, "path")?,
            DiscussionCount {
                total: count(row, "total")?,
                open: count(row, "open")?,
            },
        ))
    })
    .collect()
}

/// Refuses an append whose refresh read other discussions than the review
/// holds now: one added or removed meanwhile was not re-anchored, and
/// writing the round would leave it anchored to the one before.
pub(super) async fn ensure_unchanged_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    read: &[DiscussionId],
) -> Result<()> {
    let stored: Vec<String> =
        sqlx::query_scalar("SELECT id FROM git_review_discussions WHERE review_id = ?")
            .bind(review.as_str())
            .fetch_all(&mut **tx)
            .await
            .map_err(db_error("read the review's discussions"))?;
    let stored: HashSet<&str> = stored.iter().map(String::as_str).collect();
    let read: HashSet<&str> = read.iter().map(DiscussionId::as_str).collect();
    if stored != read {
        return Err(AppError::Conflict(
            "The review's discussions changed while it was being refreshed. Try again.".to_owned(),
        ));
    }
    Ok(())
}

/// Writes one discussion's new anchor: the columns the file list and the
/// columns read, and the whole anchor as JSON.
pub(super) async fn update_anchor_in(tx: &mut WriteTx, update: &AnchorUpdate) -> Result<()> {
    let anchor = &update.anchor;
    let result = sqlx::query(
        "UPDATE git_review_discussions
         SET snapshot_id = ?, path = ?, side = ?, start_line = ?, line_count = ?,
             anchor_json = ?, anchor_status = ?
         WHERE id = ?",
    )
    .bind(anchor.snapshot_id.as_str())
    .bind(anchor.path.as_str())
    .bind(anchor.side.as_str())
    .bind(i64::from(anchor.lines.start()))
    .bind(i64::from(anchor.lines.count()))
    .bind(anchor_to_json(anchor)?)
    .bind(update.status.as_str())
    .bind(update.discussion.as_str())
    .execute(&mut **tx)
    .await
    .map_err(db_error("move a discussion"))?;
    if result.rows_affected() == 0 {
        return Err(AppError::Conflict(
            "A discussion was removed while the review was being refreshed. Try again.".to_owned(),
        ));
    }
    Ok(())
}

/// A discussion row for a test to start from, with its first comment.
#[cfg(test)]
pub struct TestDiscussion<'a> {
    pub id: &'a str,
    pub review: &'a ReviewId,
    pub anchor: &'a Anchor,
    pub status: AnchorStatus,
    pub resolved: bool,
    /// The first comment's author and status.
    pub comment: (&'a str, &'a str),
}

/// Stands in for the discussions feature until it lands: inserts the
/// discussion and its first comment, so refresh and counting have something
/// to move.
#[cfg(test)]
pub async fn insert_test_discussion(db: &Database, discussion: &TestDiscussion<'_>) -> Result<()> {
    let anchor = discussion.anchor;
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("add a discussion"))?;
    sqlx::query(
        "INSERT INTO git_review_discussions
            (id, review_id, snapshot_id, path, side, start_line, line_count, anchor_json,
             anchor_status, state, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, 1)",
    )
    .bind(discussion.id)
    .bind(discussion.review.as_str())
    .bind(anchor.snapshot_id.as_str())
    .bind(anchor.path.as_str())
    .bind(anchor.side.as_str())
    .bind(i64::from(anchor.lines.start()))
    .bind(i64::from(anchor.lines.count()))
    .bind(anchor_to_json(anchor)?)
    .bind(discussion.status.as_str())
    .bind(if discussion.resolved {
        "resolved"
    } else {
        "open"
    })
    .execute(&mut *tx)
    .await
    .map_err(db_error("add a discussion"))?;
    sqlx::query(
        "INSERT INTO git_review_comments
            (id, discussion_id, author, kind, body, status, created_at)
         VALUES (?, ?, ?, 'comment', 'A comment', ?, 1)",
    )
    .bind(format!("{}-comment", discussion.id))
    .bind(discussion.id)
    .bind(discussion.comment.0)
    .bind(discussion.comment.1)
    .execute(&mut *tx)
    .await
    .map_err(db_error("add a comment"))?;
    tx.commit().await.map_err(db_error("add a discussion"))
}
