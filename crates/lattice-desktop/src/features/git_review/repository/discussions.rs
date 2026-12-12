//! Discussions and the comments in them (design §4.4, §8.1, §8.2): what a
//! refresh moves, what the page lists, and every way a discussion changes.
//!
//! A discussion is an aggregate (`domain::git_review::Discussion`): the rules
//! about who may edit what, when a draft becomes the user's record and when
//! the last comment takes the discussion with it are the domain's. This
//! module only keeps what the domain decided. Every change is one unit of
//! work: [`edit`] reads the discussions a change names, lets the use case
//! apply domain rules to them, and writes what differs, in the same
//! transaction, so a refused rule or a failed write leaves nothing half done.
//!
//! The columns the file list and the columns read (`path`, `side`,
//! `start_line`, `line_count`) are written beside the anchor's JSON, which is
//! what is read back.

use super::forge_records::{forge_author_from_json, forge_author_to_json};
use super::records::{anchor_from_json, anchor_to_json};
use super::{count, db_error, integer, optional_integer, optional_text, text};
use crate::features::git_review::errors::{review_not_found, unreadable};
use lattice_core::domain::git_review::{
    Anchor, AnchorStatus, Author, Comment, CommentBody, CommentId, CommentKind, CommentStatus,
    Discussion, DiscussionId, DiscussionState, Origin, PublishState, RepoPath, ReviewId,
    SnapshotId, Suggestion,
};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use sqlx::sqlite::SqliteRow;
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

/// The paths a file's discussions are kept under: the one it has now and, for
/// a renamed or copied file, the one it had.
#[derive(Debug, Clone, Copy)]
pub struct FileScope<'a> {
    pub path: &'a RepoPath,
    pub old_path: Option<&'a RepoPath>,
}

/// Which discussions a change reads.
#[derive(Debug, Clone, Copy)]
pub enum Select<'a> {
    Discussion(&'a DiscussionId),
    /// The discussions that hold these comments.
    Comments(&'a [CommentId]),
}

/// The discussions a change has loaded, for the use case to apply domain
/// rules to. Taking a discussion out ([`Editing::remove`]) deletes it with the
/// rest of what the change writes.
#[derive(Debug)]
pub struct Editing {
    loaded: Vec<Discussion>,
    removed: Vec<DiscussionId>,
}

impl Editing {
    /// The loaded discussion `id`, unless the change took it out.
    pub fn discussion(&mut self, id: &DiscussionId) -> Option<&mut Discussion> {
        let removed = &self.removed;
        self.loaded
            .iter_mut()
            .find(|discussion| &discussion.id == id && !removed.contains(&discussion.id))
    }

    /// The loaded discussion that holds `comment`.
    pub fn holding(&mut self, comment: &CommentId) -> Option<&mut Discussion> {
        let removed = &self.removed;
        self.loaded.iter_mut().find(|discussion| {
            discussion.comment(comment).is_some() && !removed.contains(&discussion.id)
        })
    }

    /// Deletes the discussion with its comments when the change is written.
    pub fn remove(&mut self, id: DiscussionId) {
        if !self.removed.contains(&id) {
            self.removed.push(id);
        }
    }
}

pub fn comment_gone() -> AppError {
    AppError::NotFound("That comment no longer exists.".to_owned())
}

pub fn discussion_gone() -> AppError {
    AppError::NotFound("That discussion no longer exists.".to_owned())
}

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to save the discussion: {error}"))
}

fn bad_discussion(error: impl std::fmt::Display) -> AppError {
    unreadable("discussion", error)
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

/// Starts a discussion: the discussion, its first comment and the review's
/// `updated_at`, in one unit of work. Refused when the anchor's round is no
/// longer the review's latest: a refresh that landed while the person was
/// writing would otherwise leave the discussion anchored to a round it was
/// never re-anchored out of.
pub async fn insert_discussion(db: &Database, discussion: &Discussion, now: i64) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    ensure_latest_round_in(
        &mut tx,
        &discussion.review_id,
        &discussion.anchor.snapshot_id,
    )
    .await?;
    insert_discussion_in(&mut tx, discussion).await?;
    bump_review_in(&mut tx, &discussion.review_id, now).await?;
    tx.commit().await.map_err(save_error)
}

/// Reads the discussions `select` names, lets `change` apply the domain's
/// rules to them, and writes what it did (the changed discussions, the ones it
/// took out, and the `updated_at` of their reviews), all in one unit of work.
/// Nothing is written when `change` or a write fails. Returns the discussions
/// that remain, as they now are.
pub async fn edit(
    db: &Database,
    select: Select<'_>,
    now: i64,
    change: impl FnOnce(&mut Editing) -> Result<()>,
) -> Result<Vec<Discussion>> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let kept = edit_in(&mut tx, select, now, change).await?;
    tx.commit().await.map_err(save_error)?;
    Ok(kept)
}

/// [`edit`] inside a unit of work that is the caller's, for a change that
/// goes with writes of another kind and must stand or fall with them.
pub(super) async fn edit_in(
    tx: &mut WriteTx,
    select: Select<'_>,
    now: i64,
    change: impl FnOnce(&mut Editing) -> Result<()>,
) -> Result<Vec<Discussion>> {
    let loaded = load_in(tx, select).await?;
    let before = loaded.clone();
    let mut editing = Editing {
        loaded,
        removed: Vec::new(),
    };
    change(&mut editing)?;
    let Editing { loaded, removed } = editing;
    let mut kept = Vec::new();
    let mut touched: Vec<ReviewId> = Vec::new();
    for (after, before) in loaded.into_iter().zip(&before) {
        let changed = if removed.contains(&after.id) {
            delete_discussion_in(tx, &after.id).await?;
            true
        } else {
            let changed = &after != before;
            if changed {
                save_discussion_in(tx, before, &after).await?;
            }
            kept.push(after);
            changed
        };
        if changed && !touched.contains(&before.review_id) {
            touched.push(before.review_id.clone());
        }
    }
    for review in &touched {
        bump_review_in(tx, review, now).await?;
    }
    Ok(kept)
}

/// Records that the comments `ids` went into a handoff at `at`, in one unit of
/// work: the discussions that hold them are read, the domain refuses a draft
/// among them (`Discussion::mark_sent`), and the marks are written. A comment
/// that is gone, or a draft, leaves every other mark unwritten.
pub async fn mark_sent(db: &Database, ids: &[CommentId], at: i64) -> Result<()> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    let mut held_in = load_in(&mut tx, Select::Comments(ids)).await?;
    for discussion in &mut held_in {
        let held: Vec<CommentId> = ids
            .iter()
            .filter(|id| discussion.comment(id).is_some())
            .cloned()
            .collect();
        discussion.mark_sent(&held, at)?;
    }
    let marked = mark_sent_in(&mut tx, ids, at).await?;
    if usize::try_from(marked).ok() != Some(ids.len()) {
        return Err(AppError::Conflict(
            "Some of those comments changed while they were being marked as sent. Try again."
                .to_owned(),
        ));
    }
    tx.commit().await.map_err(save_error)
}

/// Records that the posted comments `ids` went into a handoff at `at`, and
/// returns how many were marked. A draft is never marked: it is not part of
/// the user's record yet, so a handoff cannot have carried it. Being sent is
/// not a change to the conversation, so no `updated_at` moves.
async fn mark_sent_in(tx: &mut WriteTx, ids: &[CommentId], at: i64) -> Result<u32> {
    let mut marked = 0u32;
    for id in ids {
        let result = sqlx::query(
            "UPDATE git_review_comments SET sent_at = ? WHERE id = ? AND status = 'posted'",
        )
        .bind(at)
        .bind(id.as_str())
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
        marked = marked.saturating_add(u32::try_from(result.rows_affected()).unwrap_or(u32::MAX));
    }
    Ok(marked)
}

pub(super) async fn ensure_latest_round_in(
    tx: &mut WriteTx,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<()> {
    let latest: Option<String> = sqlx::query_scalar(
        "SELECT id FROM git_review_snapshots WHERE review_id = ? ORDER BY sequence DESC LIMIT 1",
    )
    .bind(review.as_str())
    .fetch_optional(&mut **tx)
    .await
    .map_err(db_error("read the review's latest round"))?;
    match latest {
        Some(latest) if latest == snapshot.as_str() => Ok(()),
        Some(_) => Err(AppError::Conflict(
            "The review was refreshed while this was being written. Open its latest round and write it again."
                .to_owned(),
        )),
        None => Err(review_not_found()),
    }
}

/// Marks the review touched. It never moves back, even if the clock does.
async fn bump_review_in(tx: &mut WriteTx, review: &ReviewId, now: i64) -> Result<()> {
    let result = sqlx::query("UPDATE git_reviews SET updated_at = MAX(updated_at, ?) WHERE id = ?")
        .bind(now)
        .bind(review.as_str())
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
    if result.rows_affected() == 0 {
        return Err(review_not_found());
    }
    Ok(())
}

pub(super) async fn insert_discussion_in(tx: &mut WriteTx, discussion: &Discussion) -> Result<()> {
    let anchor = &discussion.anchor;
    sqlx::query(
        "INSERT INTO git_review_discussions
            (id, review_id, snapshot_id, path, side, start_line, line_count, anchor_json,
             anchor_status, state, origin, forge_thread_id, forge_url, created_at, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(discussion.id.as_str())
    .bind(discussion.review_id.as_str())
    .bind(anchor.snapshot_id.as_str())
    .bind(anchor.path.as_str())
    .bind(anchor.side.as_str())
    .bind(i64::from(anchor.lines.start()))
    .bind(i64::from(anchor.lines.count()))
    .bind(anchor_to_json(anchor)?)
    .bind(discussion.anchor_status.as_str())
    .bind(discussion.state.as_str())
    .bind(discussion.origin.as_str())
    .bind(discussion.forge_thread_id.as_deref())
    .bind(discussion.forge_url.as_deref())
    .bind(discussion.created_at)
    .bind(discussion.updated_at)
    .execute(&mut **tx)
    .await
    .map_err(save_error)?;
    for comment in &discussion.comments {
        insert_comment_in(tx, &discussion.id, comment).await?;
    }
    Ok(())
}

async fn insert_comment_in(
    tx: &mut WriteTx,
    discussion: &DiscussionId,
    comment: &Comment,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO git_review_comments
            (id, discussion_id, author, kind, body, suggestion, status, conversation_id,
             message_id, sent_at, created_at, edited_at, forge_comment_id, forge_author_json,
             forge_url, publish_state, publish_error)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(comment.id.as_str())
    .bind(discussion.as_str())
    .bind(comment.author.as_str())
    .bind(comment.kind.as_str())
    .bind(comment.body.as_str())
    .bind(comment.suggestion.as_ref().map(Suggestion::as_str))
    .bind(comment.status.as_str())
    .bind(comment.conversation_id.as_deref())
    .bind(comment.message_id.as_deref())
    .bind(comment.sent_at)
    .bind(comment.created_at)
    .bind(comment.edited_at)
    .bind(comment.forge_comment_id.as_deref())
    .bind(
        comment
            .forge_author
            .as_ref()
            .map(forge_author_to_json)
            .transpose()?,
    )
    .bind(comment.forge_url.as_deref())
    .bind(comment.publish.as_str())
    .bind(comment.publish_error.as_deref())
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(save_error)
}

/// Writes what differs between `before` and `after`: the discussion's state,
/// and the comments that were added, changed or taken out. The anchor is not
/// part of it: a refresh moves that.
pub(super) async fn save_discussion_in(
    tx: &mut WriteTx,
    before: &Discussion,
    after: &Discussion,
) -> Result<()> {
    if before.state != after.state
        || before.updated_at != after.updated_at
        || before.origin != after.origin
        || before.forge_thread_id != after.forge_thread_id
        || before.forge_url != after.forge_url
    {
        sqlx::query(
            "UPDATE git_review_discussions
             SET state = ?, updated_at = ?, origin = ?, forge_thread_id = ?, forge_url = ?
             WHERE id = ?",
        )
        .bind(after.state.as_str())
        .bind(after.updated_at)
        .bind(after.origin.as_str())
        .bind(after.forge_thread_id.as_deref())
        .bind(after.forge_url.as_deref())
        .bind(after.id.as_str())
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
    }
    for comment in &after.comments {
        match before.comment(&comment.id) {
            None => insert_comment_in(tx, &after.id, comment).await?,
            Some(old) if old != comment => update_comment_in(tx, comment).await?,
            Some(_) => {}
        }
    }
    for old in &before.comments {
        if after.comment(&old.id).is_none() {
            sqlx::query("DELETE FROM git_review_comments WHERE id = ?")
                .bind(old.id.as_str())
                .execute(&mut **tx)
                .await
                .map_err(save_error)?;
        }
    }
    Ok(())
}

/// A comment's own fields, and what the code host says of it: its id, who
/// wrote it, where it is, and how far publishing has got. Who drafted it in
/// which chat never changes.
async fn update_comment_in(tx: &mut WriteTx, comment: &Comment) -> Result<()> {
    sqlx::query(
        "UPDATE git_review_comments
         SET kind = ?, body = ?, suggestion = ?, status = ?, sent_at = ?, edited_at = ?,
             forge_comment_id = ?, forge_author_json = ?, forge_url = ?, publish_state = ?,
             publish_error = ?
         WHERE id = ?",
    )
    .bind(comment.kind.as_str())
    .bind(comment.body.as_str())
    .bind(comment.suggestion.as_ref().map(Suggestion::as_str))
    .bind(comment.status.as_str())
    .bind(comment.sent_at)
    .bind(comment.edited_at)
    .bind(comment.forge_comment_id.as_deref())
    .bind(
        comment
            .forge_author
            .as_ref()
            .map(forge_author_to_json)
            .transpose()?,
    )
    .bind(comment.forge_url.as_deref())
    .bind(comment.publish.as_str())
    .bind(comment.publish_error.as_deref())
    .bind(comment.id.as_str())
    .execute(&mut **tx)
    .await
    .map(|_| ())
    .map_err(save_error)
}

pub(super) async fn delete_discussion_in(tx: &mut WriteTx, id: &DiscussionId) -> Result<()> {
    sqlx::query("DELETE FROM git_review_comments WHERE discussion_id = ?")
        .bind(id.as_str())
        .execute(&mut **tx)
        .await
        .map_err(save_error)?;
    sqlx::query("DELETE FROM git_review_discussions WHERE id = ?")
        .bind(id.as_str())
        .execute(&mut **tx)
        .await
        .map(|_| ())
        .map_err(save_error)
}

async fn load_in(tx: &mut WriteTx, select: Select<'_>) -> Result<Vec<Discussion>> {
    match select {
        Select::Discussion(id) => Ok(vec![discussion_in(tx, id)
            .await?
            .ok_or_else(discussion_gone)?]),
        Select::Comments(ids) => {
            let mut loaded: Vec<Discussion> = Vec::new();
            for id in ids {
                if loaded
                    .iter()
                    .any(|discussion| discussion.comment(id).is_some())
                {
                    continue;
                }
                loaded.push(
                    discussion_holding_in(tx, id)
                        .await?
                        .ok_or_else(comment_gone)?,
                );
            }
            Ok(loaded)
        }
    }
}

/// The discussion that holds comment `id`.
async fn discussion_holding_in(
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

pub(super) async fn discussion_in(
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

/// Inserts a discussion and its first comment with the state and statuses a
/// test asks for, without the rules a real write goes through (the round it
/// is anchored to need not be the latest, a comment may be any author): for
/// tests of what refresh and counting do with discussions that already exist.
#[cfg(test)]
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
