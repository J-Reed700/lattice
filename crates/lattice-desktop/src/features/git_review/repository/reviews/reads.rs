//! Read queries for reviews, rounds, changed files, and "viewed" marks.

use super::rows::{
    bad_mark, file_from_row, file_select, review_from_row, review_select, snapshot_from_row,
    snapshot_select,
};
use super::{ReviewRecord, ReviewSummary, SnapshotContext, SnapshotListing, SnapshotRecord};
use crate::features::git_review::repository::{count, db_error, discussions, integer, text};
use lattice_core::domain::git_review::viewed::Mark;
use lattice_core::domain::git_review::{BlobId, FileChange, RepoPath, ReviewId, Side, SnapshotId};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::Result;
use sqlx::SqliteConnection;

/// The ids of the review's top-level conversations; their tangents go with
/// them when they are deleted.
pub async fn review_conversations(db: &Database, id: &ReviewId) -> Result<Vec<String>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("list the review's conversations"))?;
    let ids = sqlx::query_scalar(
        "SELECT id FROM conversations WHERE review_id = ? AND tangent_parent_id IS NULL",
    )
    .bind(id.as_str())
    .fetch_all(&mut *read)
    .await
    .map_err(db_error("list the review's conversations"))?;
    read.commit()
        .await
        .map_err(db_error("list the review's conversations"))?;
    Ok(ids)
}

pub async fn review_record(db: &Database, id: &ReviewId) -> Result<Option<ReviewRecord>> {
    let mut read = db.begin_read().await.map_err(db_error("read the review"))?;
    let review = review_in(&mut read, id).await?;
    read.commit().await.map_err(db_error("read the review"))?;
    Ok(review)
}

/// The review and its latest round, read together.
pub async fn review_with_latest(
    db: &Database,
    id: &ReviewId,
) -> Result<Option<(ReviewRecord, SnapshotRecord)>> {
    let mut read = db.begin_read().await.map_err(db_error("read the review"))?;
    let Some(review) = review_in(&mut read, id).await? else {
        return Ok(None);
    };
    let latest = latest_snapshot_in(&mut read, id).await?;
    read.commit().await.map_err(db_error("read the review"))?;
    Ok(latest.map(|snapshot| (review, snapshot)))
}

async fn review_in(conn: &mut SqliteConnection, id: &ReviewId) -> Result<Option<ReviewRecord>> {
    sqlx::query(concat!(review_select!(), " WHERE id = ?"))
        .bind(id.as_str())
        .fetch_optional(&mut *conn)
        .await
        .map_err(db_error("read the review"))?
        .as_ref()
        .map(review_from_row)
        .transpose()
}

pub(super) async fn latest_snapshot_in(
    conn: &mut SqliteConnection,
    review: &ReviewId,
) -> Result<Option<SnapshotRecord>> {
    sqlx::query(concat!(
        snapshot_select!(),
        " WHERE review_id = ? ORDER BY sequence DESC LIMIT 1"
    ))
    .bind(review.as_str())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error("read the review's latest round"))?
    .as_ref()
    .map(snapshot_from_row)
    .transpose()
}

/// Reviews, most recently touched first, each with its latest round; those of
/// one repository when `root` is given.
pub async fn list_reviews(db: &Database, root: Option<&str>) -> Result<Vec<ReviewSummary>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("list the reviews"))?;
    let summaries = summaries_in(&mut read, root, None).await?;
    read.commit().await.map_err(db_error("list the reviews"))?;
    Ok(summaries)
}

pub async fn review_summary(db: &Database, id: &ReviewId) -> Result<Option<ReviewSummary>> {
    let mut read = db.begin_read().await.map_err(db_error("read the review"))?;
    let summaries = summaries_in(&mut read, None, Some(id)).await?;
    read.commit().await.map_err(db_error("read the review"))?;
    Ok(summaries.into_iter().next())
}

/// Every review has a first round the moment it exists, so the join drops
/// none.
async fn summaries_in(
    conn: &mut SqliteConnection,
    root: Option<&str>,
    id: Option<&ReviewId>,
) -> Result<Vec<ReviewSummary>> {
    sqlx::query(
        "SELECT r.id AS r_id, r.root AS r_root, r.title AS r_title,
                r.comparison_json AS r_comparison, r.lens_json AS r_lens_json,
                r.state AS r_state,
                r.created_at AS r_created_at, r.updated_at AS r_updated_at,
                s.id, s.review_id, s.sequence, s.base_commit, s.merge_base, s.head_kind,
                s.head_commit, s.fingerprint, s.truncated, s.created_at,
                (SELECT COUNT(*) FROM git_review_files f WHERE f.snapshot_id = s.id)
                    AS files_changed,
                (SELECT COALESCE(SUM(f.added), 0) FROM git_review_files f
                    WHERE f.snapshot_id = s.id AND f.generated IS NULL) AS added,
                (SELECT COALESCE(SUM(f.removed), 0) FROM git_review_files f
                    WHERE f.snapshot_id = s.id AND f.generated IS NULL) AS removed,
                (SELECT COUNT(*) FROM git_review_files f
                    WHERE f.snapshot_id = s.id AND f.added IS NULL AND f.binary = 0
                      AND f.generated IS NULL AND f.status != 'submodule') AS stats_pending,
                (SELECT COUNT(*) FROM git_review_discussions d
                    WHERE d.review_id = r.id AND d.state = 'open') AS open_discussions,
                (SELECT COUNT(*) FROM git_review_comments c
                    JOIN git_review_discussions d ON d.id = c.discussion_id
                    WHERE d.review_id = r.id AND c.status = 'draft') AS draft_comments,
                (SELECT COUNT(*) FROM git_review_comments c
                    JOIN git_review_discussions d ON d.id = c.discussion_id
                    WHERE d.review_id = r.id AND c.status = 'posted' AND c.author != 'forge'
                      AND c.sent_at IS NULL) AS unsent_comments
         FROM git_reviews r
         JOIN git_review_snapshots s ON s.review_id = r.id
           AND s.sequence = (SELECT MAX(sequence) FROM git_review_snapshots
                             WHERE review_id = r.id)
         WHERE (?1 IS NULL OR r.root = ?1) AND (?2 IS NULL OR r.id = ?2)
         ORDER BY r.updated_at DESC, r.id",
    )
    .bind(root)
    .bind(id.map(ReviewId::as_str))
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("list the reviews"))?
    .iter()
    .map(|row| -> Result<ReviewSummary> {
        Ok(ReviewSummary {
            review: review_from_row(row)?,
            snapshot: snapshot_from_row(row)?,
            files_changed: count(row, "files_changed")?,
            added: count(row, "added")?,
            removed: count(row, "removed")?,
            stats_pending: count(row, "stats_pending")?,
            open_discussions: count(row, "open_discussions")?,
            draft_comments: count(row, "draft_comments")?,
            unsent_comments: count(row, "unsent_comments")?,
        })
    })
    .collect()
}

/// A round of the review with its files, the review's marks and its
/// discussion counts, in one read; `None` when the review has no such round.
pub async fn snapshot_listing(
    db: &Database,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotListing>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's files"))?;
    let Some(context) = context_in(&mut read, review, snapshot).await? else {
        return Ok(None);
    };
    let files = files_in(&mut read, snapshot).await?;
    let marks = marks_in(&mut read, review).await?;
    let discussions = discussions::counts_in(&mut read, review).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's files"))?;
    Ok(Some(SnapshotListing {
        context,
        files,
        marks,
        discussions,
    }))
}

/// A round with its review and the review's latest round number; `None` when
/// the review has no such round.
pub async fn snapshot_context(
    db: &Database,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotContext>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's round"))?;
    let context = context_in(&mut read, review, snapshot).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's round"))?;
    Ok(context)
}

async fn context_in(
    conn: &mut SqliteConnection,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotContext>> {
    let Some(record) = review_in(conn, review).await? else {
        return Ok(None);
    };
    let Some(round) = snapshot_in(conn, review, snapshot).await? else {
        return Ok(None);
    };
    let latest_sequence = latest_snapshot_in(conn, review)
        .await?
        .map_or(round.sequence, |latest| latest.sequence);
    Ok(Some(SnapshotContext {
        review: record,
        snapshot: round,
        latest_sequence,
    }))
}

/// Every file of a round, in tree order.
pub async fn snapshot_files(db: &Database, snapshot: &SnapshotId) -> Result<Vec<FileChange>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's files"))?;
    let files = files_in(&mut read, snapshot).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's files"))?;
    Ok(files)
}

/// Every file of the most recent baseline round for a `FolderBaseline` review
/// (the latest round whose fingerprint starts with `folder-base:`, falling back
/// to Round 1 for legacy reviews), in tree order.
pub async fn latest_folder_baseline_files(
    db: &Database,
    review: &ReviewId,
) -> Result<Option<Vec<FileChange>>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's baseline files"))?;
    let snapshot_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM git_review_snapshots
         WHERE review_id = ?1
           AND (fingerprint LIKE 'folder-base:%' OR sequence = 1)
         ORDER BY
           CASE WHEN fingerprint LIKE 'folder-base:%' THEN 0 ELSE 1 END,
           sequence DESC
         LIMIT 1",
    )
    .bind(review.as_str())
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the review's baseline files"))?;
    let files = match snapshot_id {
        Some(raw) => {
            let id = SnapshotId::parse(&raw).map_err(super::rows::bad_round)?;
            Some(files_in(&mut read, &id).await?)
        }
        None => None,
    };
    read.commit()
        .await
        .map_err(db_error("read the review's baseline files"))?;
    Ok(files)
}

/// Every file of the round numbered `sequence` (1-based) in `review`, in tree
/// order; `None` when the review has no such round.
#[allow(dead_code)]
pub async fn snapshot_files_by_sequence(
    db: &Database,
    review: &ReviewId,
    sequence: u32,
) -> Result<Option<Vec<FileChange>>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's round files"))?;
    let snapshot_id: Option<String> = sqlx::query_scalar(
        "SELECT id FROM git_review_snapshots WHERE review_id = ? AND sequence = ?",
    )
    .bind(review.as_str())
    .bind(i64::from(sequence))
    .fetch_optional(&mut *read)
    .await
    .map_err(db_error("read the review's round files"))?;
    let files = match snapshot_id {
        Some(raw) => {
            let id = SnapshotId::parse(&raw).map_err(super::rows::bad_round)?;
            Some(files_in(&mut read, &id).await?)
        }
        None => None,
    };
    read.commit()
        .await
        .map_err(db_error("read the review's round files"))?;
    Ok(files)
}

/// One file of a round; `None` when the round does not list it.
pub async fn snapshot_file(
    db: &Database,
    snapshot: &SnapshotId,
    path: &RepoPath,
) -> Result<Option<FileChange>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's file"))?;
    let file = file_in(&mut read, snapshot, path).await?;
    read.commit()
        .await
        .map_err(db_error("read the review's file"))?;
    Ok(file)
}

pub(super) async fn file_in(
    conn: &mut SqliteConnection,
    snapshot: &SnapshotId,
    path: &RepoPath,
) -> Result<Option<FileChange>> {
    sqlx::query(concat!(
        file_select!(),
        " WHERE snapshot_id = ? AND path = ?"
    ))
    .bind(snapshot.as_str())
    .bind(path.as_str())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error("read the review's file"))?
    .as_ref()
    .map(file_from_row)
    .transpose()
}

/// The file of a round whose version on `side` is under `path`: for the base
/// side of a renamed or copied file, the name it had. `None` when the round
/// lists no such file.
pub async fn snapshot_file_on(
    db: &Database,
    snapshot: &SnapshotId,
    path: &RepoPath,
    side: Side,
) -> Result<Option<FileChange>> {
    let mut read = db
        .begin_read()
        .await
        .map_err(db_error("read the review's file"))?;
    let query = match side {
        Side::Head => sqlx::query(concat!(
            file_select!(),
            " WHERE snapshot_id = ? AND path = ? ORDER BY position LIMIT 1"
        )),
        Side::Base => sqlx::query(concat!(
            file_select!(),
            " WHERE snapshot_id = ? AND COALESCE(old_path, path) = ? ORDER BY position LIMIT 1"
        )),
    };
    let row = query
        .bind(snapshot.as_str())
        .bind(path.as_str())
        .fetch_optional(&mut *read)
        .await
        .map_err(db_error("read the review's file"))?;
    read.commit()
        .await
        .map_err(db_error("read the review's file"))?;
    row.as_ref().map(file_from_row).transpose()
}

async fn snapshot_in(
    conn: &mut SqliteConnection,
    review: &ReviewId,
    snapshot: &SnapshotId,
) -> Result<Option<SnapshotRecord>> {
    sqlx::query(concat!(
        snapshot_select!(),
        " WHERE review_id = ? AND id = ?"
    ))
    .bind(review.as_str())
    .bind(snapshot.as_str())
    .fetch_optional(&mut *conn)
    .await
    .map_err(db_error("read the review's round"))?
    .as_ref()
    .map(snapshot_from_row)
    .transpose()
}

async fn files_in(conn: &mut SqliteConnection, snapshot: &SnapshotId) -> Result<Vec<FileChange>> {
    sqlx::query(concat!(
        file_select!(),
        " WHERE snapshot_id = ? ORDER BY position"
    ))
    .bind(snapshot.as_str())
    .fetch_all(&mut *conn)
    .await
    .map_err(db_error("read the review's files"))?
    .iter()
    .map(file_from_row)
    .collect()
}

async fn marks_in(conn: &mut SqliteConnection, review: &ReviewId) -> Result<Vec<Mark>> {
    sqlx::query("SELECT path, viewed_blob, viewed_at FROM git_review_marks WHERE review_id = ?")
        .bind(review.as_str())
        .fetch_all(&mut *conn)
        .await
        .map_err(db_error("read the review's marks"))?
        .iter()
        .map(|row| -> Result<Mark> {
            Ok(Mark {
                path: RepoPath::parse(&text(row, "path")?).map_err(bad_mark)?,
                blob: BlobId::parse(&text(row, "viewed_blob")?).map_err(bad_mark)?,
                viewed_at: integer(row, "viewed_at")?,
            })
        })
        .collect()
}
