//! What Review keeps about the conversations that read it, and the small
//! reads a chat turn and a handoff need beside the review's own tables
//! (design §8.2, §10).
//!
//! A conversation is bound to a review by `conversations.review_id`, a column
//! the chat's table owns and Review writes; the review's tables point at the
//! conversation only as "the chat that drafted this comment". SQL stays in
//! data modules, so what the binding and the handoff read lives here.

use lattice_core::domain::git_review::{CommentId, ReviewId};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::{AppError, Result};

fn db_error<E: std::fmt::Display>(action: &'static str) -> impl Fn(E) -> AppError {
    move |error| AppError::Database(format!("Failed to {action}: {error}"))
}

/// What a bind decides on: where the conversation is bound now, and the
/// folder the review was made in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingFacts {
    /// `None` when the conversation does not exist.
    pub conversation: Option<ConversationFacts>,
    /// `None` when the review does not exist; the inner `None` is a review
    /// with no folder on disk.
    pub review_root: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationFacts {
    /// The folder the conversation is bound to as an Explorer thread.
    pub explorer_root: Option<String>,
    /// The review it is bound to already.
    pub review_id: Option<String>,
}

/// The review a conversation reads, when it reads one.
pub async fn conversation_review(db: &Database, conversation_id: &str) -> Result<Option<ReviewId>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the conversation's review"))?;
    let bound: Option<Option<String>> =
        sqlx::query_scalar("SELECT review_id FROM conversations WHERE id = ?")
            .bind(conversation_id)
            .fetch_optional(&mut *read)
            .await
            .map_err(db_error("read the conversation's review"))?;
    read.commit()
        .await
        .map_err(db_error("read the conversation's review"))?;
    bound
        .flatten()
        .map(|id| {
            ReviewId::parse(&id).map_err(|error| {
                AppError::InvalidData(format!(
                    "A conversation names a review that cannot be read: {error}"
                ))
            })
        })
        .transpose()
}

/// Binds the conversation to the review, when `decide` accepts what they are:
/// the facts are read and the column is written in one unit of work, so what
/// was decided on is what is written over.
pub async fn bind_conversation(
    db: &Database,
    conversation_id: &str,
    review: &ReviewId,
    decide: impl FnOnce(&BindingFacts) -> Result<()>,
) -> Result<()> {
    let mut tx = db
        .begin_write()
        .await
        .map_err(db_error("bind the conversation to the review"))?;
    let conversation: Option<(Option<String>, Option<String>)> =
        sqlx::query_as("SELECT explorer_root, review_id FROM conversations WHERE id = ?")
            .bind(conversation_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error("bind the conversation to the review"))?;
    let review_root: Option<Option<String>> =
        sqlx::query_scalar("SELECT root FROM git_reviews WHERE id = ?")
            .bind(review.as_str())
            .fetch_optional(&mut *tx)
            .await
            .map_err(db_error("bind the conversation to the review"))?;
    decide(&BindingFacts {
        conversation: conversation.map(|(explorer_root, review_id)| ConversationFacts {
            explorer_root,
            review_id,
        }),
        review_root,
    })?;
    sqlx::query("UPDATE conversations SET review_id = ? WHERE id = ?")
        .bind(review.as_str())
        .bind(conversation_id)
        .execute(&mut *tx)
        .await
        .map_err(db_error("bind the conversation to the review"))?;
    tx.commit()
        .await
        .map_err(db_error("bind the conversation to the review"))
}

/// The review each of `ids` that exists belongs to.
pub async fn comment_reviews(
    db: &Database,
    ids: &[CommentId],
) -> Result<Vec<(CommentId, ReviewId)>> {
    let named: Vec<&str> = ids.iter().map(CommentId::as_str).collect();
    let named = serde_json::to_string(&named).map_err(|error| {
        AppError::Serialization(format!("Could not name the comments to read: {error}"))
    })?;
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the comments"))?;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT c.id, d.review_id FROM git_review_comments c
         JOIN git_review_discussions d ON d.id = c.discussion_id
         WHERE c.id IN (SELECT value FROM json_each(?))",
    )
    .bind(named)
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read the comments"))?;
    read.commit().await.map_err(db_error("read the comments"))?;
    let unreadable = |error: lattice_core::domain::git_review::GitReviewError| {
        AppError::InvalidData(format!("A stored comment is unreadable: {error}"))
    };
    rows.iter()
        .map(|(comment, review)| {
            Ok((
                CommentId::parse(comment).map_err(unreadable)?,
                ReviewId::parse(review).map_err(unreadable)?,
            ))
        })
        .collect()
}

/// The files round `sequence` of the review showed, each as its path and the
/// head version's blob: enough to say which changed since. `None` when the
/// review has no such round.
pub async fn round_versions(
    db: &Database,
    review: &ReviewId,
    sequence: u32,
) -> Result<Option<Vec<(String, Option<String>)>>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read an earlier round"))?;
    let rounds: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM git_review_snapshots WHERE review_id = ? AND sequence = ?",
    )
    .bind(review.as_str())
    .bind(i64::from(sequence))
    .fetch_one(&mut *read)
    .await
    .map_err(db_error("read an earlier round"))?;
    let files: Vec<(String, Option<String>)> = sqlx::query_as(
        "SELECT f.path, f.new_blob FROM git_review_files f
         JOIN git_review_snapshots s ON s.id = f.snapshot_id
         WHERE s.review_id = ? AND s.sequence = ?
         ORDER BY f.position",
    )
    .bind(review.as_str())
    .bind(i64::from(sequence))
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("read an earlier round"))?;
    read.commit()
        .await
        .map_err(db_error("read an earlier round"))?;
    Ok((rounds > 0).then_some(files))
}
