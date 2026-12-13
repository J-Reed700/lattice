//! Write units of work for discussions, comments, anchors, and sent marks.

use super::reads::{discussion_holding_in, discussion_in};
use super::{comment_gone, discussion_gone, save_error, AnchorUpdate, Editing, Select};
use crate::features::git_review::errors::review_not_found;
use crate::features::git_review::repository::db_error;
use crate::features::git_review::repository::forge_records::forge_author_to_json;
use crate::features::git_review::repository::records::anchor_to_json;
use lattice_core::domain::git_review::{
    Comment, CommentId, Discussion, DiscussionId, ReviewId, SnapshotId, Suggestion,
};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};
use std::collections::HashSet;

/// Refuses an append whose refresh read other discussions than the review
/// holds now: one added or removed meanwhile was not re-anchored, and
/// writing the round would leave it anchored to the one before.
pub(in crate::features::git_review::repository) async fn ensure_unchanged_in(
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
pub(in crate::features::git_review::repository) async fn update_anchor_in(
    tx: &mut WriteTx,
    update: &AnchorUpdate,
) -> Result<()> {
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
pub(in crate::features::git_review::repository) async fn edit_in(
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

pub(in crate::features::git_review::repository) async fn ensure_latest_round_in(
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

pub(in crate::features::git_review::repository) async fn insert_discussion_in(
    tx: &mut WriteTx,
    discussion: &Discussion,
) -> Result<()> {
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
pub(in crate::features::git_review::repository) async fn save_discussion_in(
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

pub(in crate::features::git_review::repository) async fn delete_discussion_in(
    tx: &mut WriteTx,
    id: &DiscussionId,
) -> Result<()> {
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
