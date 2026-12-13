//! Read queries and row decoding for discussions and comments.

use super::{bad_discussion, comment_gone, DiscussionCount, FileScope, StoredDiscussion};
use crate::features::git_review::errors::unreadable;
use crate::features::git_review::repository::forge_records::forge_author_from_json;
use crate::features::git_review::repository::records::anchor_from_json;
use crate::features::git_review::repository::{
    count, db_error, integer, optional_integer, optional_text, text,
};
use lattice_core::domain::git_review::{
    AnchorStatus, Author, Comment, CommentBody, CommentId, CommentKind, CommentStatus, Discussion,
    DiscussionId, DiscussionState, Origin, PublishState, RepoPath, ReviewId, Suggestion,
};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::Result;
use sqlx::sqlite::SqliteRow;
use sqlx::SqliteConnection;
use std::collections::HashMap;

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
                id: DiscussionId::parse(&text(row, "id")?).map_err(bad_discussion)?,
                anchor: anchor_from_json(&text(row, "anchor_json")?)?,
                status: AnchorStatus::parse(&text(row, "anchor_status")?)
                    .map_err(bad_discussion)?,
            })
        })
        .collect()
}

/// The review's discussions with their comments, in the order the columns
/// list them: by file, then line. One file's only when `scope` is given.
pub async fn list_discussions(
    db: &Database,
    review: &ReviewId,
    scope: Option<FileScope<'_>>,
) -> Result<Vec<Discussion>> {
    let path = scope.map(|scope| scope.path.as_str());
    let old_path = scope.and_then(|scope| scope.old_path).map(RepoPath::as_str);
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's discussions"))?;
    let rows = sqlx::query(
        "SELECT id, review_id, anchor_json, anchor_status, state, origin, forge_thread_id,
                forge_url, created_at, updated_at
         FROM git_review_discussions
         WHERE review_id = ?1 AND (?2 IS NULL OR path = ?2 OR path = ?3)
         ORDER BY path, start_line, created_at, id",
    )
    .bind(review.as_str())
    .bind(path)
    .bind(old_path)
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read the review's discussions"))?;
    let comment_rows = sqlx::query(
        "SELECT c.id, c.discussion_id, c.author, c.kind, c.body, c.suggestion, c.status,
                c.conversation_id, c.message_id, c.sent_at, c.created_at, c.edited_at,
                c.forge_comment_id, c.forge_author_json, c.forge_url, c.publish_state,
                c.publish_error
         FROM git_review_comments c
         JOIN git_review_discussions d ON d.id = c.discussion_id
         WHERE d.review_id = ?1 AND (?2 IS NULL OR d.path = ?2 OR d.path = ?3)
         ORDER BY c.created_at, c.rowid",
    )
    .bind(review.as_str())
    .bind(path)
    .bind(old_path)
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read the review's comments"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's discussions"))?;
    let mut by_discussion: HashMap<String, Vec<Comment>> = HashMap::new();
    for row in &comment_rows {
        by_discussion
            .entry(text(row, "discussion_id")?)
            .or_default()
            .push(comment_from_row(row)?);
    }
    rows.iter()
        .map(|row| {
            let comments = by_discussion.remove(&text(row, "id")?).unwrap_or_default();
            discussion_from_row(row, comments)
        })
        .collect()
}

/// One discussion with its comments; `None` when there is no such discussion.
pub async fn find_discussion(db: &Database, id: &DiscussionId) -> Result<Option<Discussion>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the discussion"))?;
    let found = discussion_in(&mut read, id).await?;
    read.commit()
        .await
        .map_err(db_error("read the discussion"))?;
    Ok(found)
}

/// The discussions that hold `comments`, each once, as they are now. A read:
/// a use case that only wants to look before it decides takes no write.
pub async fn discussions_holding(db: &Database, comments: &[CommentId]) -> Result<Vec<Discussion>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the comments"))?;
    let mut found: Vec<Discussion> = Vec::new();
    for id in comments {
        if found
            .iter()
            .any(|discussion| discussion.comment(id).is_some())
        {
            continue;
        }
        found.push(
            discussion_holding_in(&mut read, id)
                .await?
                .ok_or_else(comment_gone)?,
        );
    }
    read.commit().await.map_err(db_error("read the comments"))?;
    Ok(found)
}

/// Discussions per path over the whole review.
pub(in crate::features::git_review::repository) async fn counts_in(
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

/// The discussion that holds comment `id`.
pub(super) async fn discussion_holding_in(
    conn: &mut SqliteConnection,
    id: &CommentId,
) -> Result<Option<Discussion>> {
    let holder: Option<String> =
        sqlx::query_scalar("SELECT discussion_id FROM git_review_comments WHERE id = ?")
            .bind(id.as_str())
            .fetch_optional(&mut *conn)
            .await
            .map_err(db_error("read the comment"))?;
    match holder {
        Some(holder) => {
            let holder = DiscussionId::parse(&holder).map_err(bad_discussion)?;
            discussion_in(conn, &holder).await
        }
        None => Ok(None),
    }
}

pub(in crate::features::git_review::repository) async fn discussion_in(
    conn: &mut SqliteConnection,
    id: &DiscussionId,
) -> Result<Option<Discussion>> {
    let Some(row) = sqlx::query(
        "SELECT id, review_id, anchor_json, anchor_status, state, origin, forge_thread_id,
                forge_url, created_at, updated_at
         FROM git_review_discussions WHERE id = ?",
    )
    .bind(id.as_str())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error("read the discussion"))?
    else {
        return Ok(None);
    };
    let comments = sqlx::query(
        "SELECT id, discussion_id, author, kind, body, suggestion, status, conversation_id,
                message_id, sent_at, created_at, edited_at, forge_comment_id, forge_author_json,
                forge_url, publish_state, publish_error
         FROM git_review_comments WHERE discussion_id = ? ORDER BY created_at, rowid",
    )
    .bind(id.as_str())
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("read the discussion's comments"))?
    .iter()
    .map(comment_from_row)
    .collect::<Result<Vec<_>>>()?;
    discussion_from_row(&row, comments).map(Some)
}

fn discussion_from_row(row: &SqliteRow, comments: Vec<Comment>) -> Result<Discussion> {
    let discussion = Discussion {
        id: DiscussionId::parse(&text(row, "id")?).map_err(bad_discussion)?,
        review_id: ReviewId::parse(&text(row, "review_id")?).map_err(bad_discussion)?,
        anchor: anchor_from_json(&text(row, "anchor_json")?)?,
        anchor_status: AnchorStatus::parse(&text(row, "anchor_status")?).map_err(bad_discussion)?,
        state: DiscussionState::parse(&text(row, "state")?).map_err(bad_discussion)?,
        origin: Origin::parse(&text(row, "origin")?).map_err(bad_discussion)?,
        forge_thread_id: optional_text(row, "forge_thread_id")?,
        forge_url: optional_text(row, "forge_url")?,
        comments,
        created_at: integer(row, "created_at")?,
        updated_at: integer(row, "updated_at")?,
    };
    discussion.validate().map_err(bad_discussion)?;
    Ok(discussion)
}

fn comment_from_row(row: &SqliteRow) -> Result<Comment> {
    let bad =
        |error: lattice_core::domain::git_review::GitReviewError| unreadable("comment", error);
    let author = Author::parse(&text(row, "author")?).map_err(bad)?;
    Ok(Comment {
        id: CommentId::parse(&text(row, "id")?).map_err(bad)?,
        author,
        kind: CommentKind::parse(&text(row, "kind")?).map_err(bad)?,
        body: CommentBody::parse(&text(row, "body")?).map_err(bad)?,
        suggestion: optional_text(row, "suggestion")?
            .map(|suggestion| Suggestion::parse(&suggestion))
            .transpose()
            .map_err(bad)?,
        status: CommentStatus::parse(&text(row, "status")?).map_err(bad)?,
        publish: PublishState::parse(&text(row, "publish_state")?).map_err(bad)?,
        publish_error: optional_text(row, "publish_error")?,
        forge_comment_id: optional_text(row, "forge_comment_id")?,
        forge_author: optional_text(row, "forge_author_json")?
            .map(|json| forge_author_from_json(&json))
            .transpose()?,
        forge_url: optional_text(row, "forge_url")?,
        conversation_id: optional_text(row, "conversation_id")?,
        message_id: optional_text(row, "message_id")?,
        sent_at: optional_integer(row, "sent_at")?,
        created_at: integer(row, "created_at")?,
        edited_at: optional_integer(row, "edited_at")?,
    })
}
