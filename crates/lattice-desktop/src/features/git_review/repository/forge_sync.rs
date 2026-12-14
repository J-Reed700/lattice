//! Writing what a sync of a linked change request found (design §11.6, §11.9).
//!
//! The threads a host holds are merged with the discussions stored, and the
//! outcome is written in one unit of work with the link's new state. The
//! merge runs inside that unit, on the discussions as they are when it
//! holds the write lock, so a reply the person wrote while the sync was
//! reading is merged with, not written over.

use super::db_error;
use super::discussions::{
    self, delete_discussion_in, insert_discussion_in, save_discussion_in, AnchorUpdate,
};
use super::forge_links::{update_link_in, LinkState};
use super::reviews::touch_review_in;
use crate::features::git_review::errors::unreadable;
use lattice_core::domain::git_review::{Discussion, DiscussionId, ReviewId, SnapshotId};
use lattice_core::shared::persistence::{Database, WriteTx};
use lattice_core::shared::{AppError, Result};

/// A discussion a sync changed.
#[derive(Debug, Clone, PartialEq)]
pub struct ThreadUpdate {
    pub before: Discussion,
    pub after: Discussion,
    /// Where the thread now sits, when that moved.
    pub anchor: Option<AnchorUpdate>,
}

/// What a sync does to the review's discussions.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ThreadWrites {
    pub inserts: Vec<Discussion>,
    pub updates: Vec<ThreadUpdate>,
    pub deletes: Vec<DiscussionId>,
}

impl ThreadWrites {
    pub fn is_empty(&self) -> bool {
        self.inserts.is_empty() && self.updates.is_empty() && self.deletes.is_empty()
    }
}

fn save_error(error: impl std::fmt::Display) -> AppError {
    AppError::Database(format!("Failed to save what the code host said: {error}"))
}

/// Merges the host's threads into the review's discussions and keeps the
/// link's new state, all or nothing. `round` is the latest round the threads
/// were placed in: when a refresh made another meanwhile, nothing is written,
/// since the places would be those of the round before. `merge` is given the
/// review's discussions as they are now.
pub async fn apply_sync(
    db: &Database,
    review: &ReviewId,
    round: &SnapshotId,
    state: Option<&LinkState<'_>>,
    now: i64,
    merge: impl FnOnce(&[Discussion]) -> Result<ThreadWrites>,
) -> Result<ThreadWrites> {
    let mut tx = db.begin_write().await.map_err(save_error)?;
    discussions::ensure_latest_round_in(&mut tx, review, round).await?;
    let stored = load_all(&mut tx, review).await?;
    let writes = merge(&stored)?;
    for inserted in &writes.inserts {
        insert_discussion_in(&mut tx, inserted).await?;
    }
    for update in &writes.updates {
        save_discussion_in(&mut tx, &update.before, &update.after).await?;
        if let Some(anchor) = &update.anchor {
            discussions::update_anchor_in(&mut tx, anchor).await?;
        }
    }
    for gone in &writes.deletes {
        delete_discussion_in(&mut tx, gone).await?;
    }
    if let Some(state) = state {
        update_link_in(&mut tx, review, state).await?;
    }
    if !writes.is_empty() {
        touch_review_in(&mut tx, review, None, None, None, now).await?;
    }
    tx.commit().await.map_err(save_error)?;
    Ok(writes)
}

async fn load_all(tx: &mut WriteTx, review: &ReviewId) -> Result<Vec<Discussion>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM git_review_discussions WHERE review_id = ? ORDER BY created_at, id",
    )
    .bind(review.as_str())
    .fetch_all(&mut **tx)
    .await
    .map_err(db_error("read the review's discussions"))?;
    let mut loaded = Vec::with_capacity(ids.len());
    for id in ids {
        let id = DiscussionId::parse(&id).map_err(|error| unreadable("discussion", error))?;
        if let Some(found) = discussions::discussion_in(tx, &id).await? {
            loaded.push(found);
        }
    }
    Ok(loaded)
}
