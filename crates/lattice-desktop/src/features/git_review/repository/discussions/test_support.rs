//! Test-only seed helpers for inserting discussions with arbitrary states.

use crate::features::git_review::repository::db_error;
use crate::features::git_review::repository::records::anchor_to_json;
use lattice_core::domain::git_review::{Anchor, AnchorStatus, ReviewId};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::Result;

/// A discussion row for a test to start from, with its first comment.
pub struct TestDiscussion<'a> {
    pub id: &'a str,
    pub review: &'a ReviewId,
    pub anchor: &'a Anchor,
    pub status: AnchorStatus,
    pub resolved: bool,
    /// The first comment's author and status.
    pub comment: (&'a str, &'a str),
}

/// Inserts a discussion and its first comment with the state and statuses a
/// test asks for, without the rules a real write goes through (the round it
/// is anchored to need not be the latest, a comment may be any author): for
/// tests of what refresh and counting do with discussions that already exist.
pub async fn insert_test_discussion(db: &Database, discussion: &TestDiscussion<'_>) -> Result<()> {
    let anchor = discussion.anchor;
    // A comment from the code host lives in a discussion from there, which
    // has its thread's id, and is published.
    let from_host = discussion.comment.0 == "forge";
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("add a discussion"))?;
    sqlx::query(
        "INSERT INTO git_review_discussions
            (id, review_id, snapshot_id, path, side, start_line, line_count, anchor_json,
             anchor_status, state, origin, forge_thread_id, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, 1, 1)",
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
    .bind(if from_host { "forge" } else { "local" })
    .bind(from_host.then_some(discussion.id))
    .execute(&mut *tx)
    .await
    .map_err(db_error("add a discussion"))?;
    sqlx::query(
        "INSERT INTO git_review_comments
            (id, discussion_id, author, kind, body, status, publish_state, created_at)
         VALUES (?, ?, ?, 'comment', 'A comment', ?, ?, 1)",
    )
    .bind(format!("{}-comment", discussion.id))
    .bind(discussion.id)
    .bind(discussion.comment.0)
    .bind(discussion.comment.1)
    .bind(if from_host { "published" } else { "local" })
    .execute(&mut *tx)
    .await
    .map_err(db_error("add a comment"))?;
    tx.commit().await.map_err(db_error("add a discussion"))
}
