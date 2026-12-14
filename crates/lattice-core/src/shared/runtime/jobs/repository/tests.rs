#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use super::super::{Backoff, Deferral, JobStatus, NewJob, StagedResult};
use super::{JobStore, ERROR_LIMIT, JOB_COLUMNS};
use crate::shared::error::Result;
use crate::shared::persistence::Database;
use serde_json::json;
use sqlx::Row;
use std::collections::BTreeSet;

const KIND: &str = "test.repo";

async fn database() -> Database {
    Database::new(
        crate::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap(),
    )
}

fn job(operation: &str, subject: Option<&str>) -> NewJob {
    NewJob {
        kind: KIND.into(),
        subject_id: subject.map(Into::into),
        operation_id: operation.into(),
        payload_hash: format!("hash-{operation}"),
        requested: json!({"op": operation}),
        progress_total: 2,
        message: "Queued".into(),
    }
}

#[tokio::test]
async fn job_columns_stay_aligned_with_jobs_table_schema() -> Result<()> {
    let db = database().await;
    let mut read = db.begin_read().await?;
    let rows = sqlx::query("PRAGMA table_info(jobs)")
        .fetch_all(&mut *read)
        .await?;
    read.commit().await?;

    let actual: BTreeSet<String> = rows.iter().map(|r| r.get::<String, _>("name")).collect();
    let mut expected: BTreeSet<String> = JOB_COLUMNS.iter().map(|&c| c.to_owned()).collect();
    // Internal scheduler/recovery columns not exposed on JobRecord.
    for internal in ["saved_work", "recovery_mark", "unsaved_starts"] {
        expected.insert(internal.to_owned());
    }
    assert_eq!(actual, expected);
    Ok(())
}

#[tokio::test]
async fn full_vs_summary_reads_distinguish_unloaded_from_null_staged_result() -> Result<()> {
    let db = database().await;
    let store = JobStore::new(db.clone());
    let id = store.submit(&job("null-staged", Some("s"))).await?.id;

    assert_eq!(store.get(&id).await?.staged_result, StagedResult::None);
    assert_eq!(
        store.get_summary(&id).await?.staged_result,
        StagedResult::NotLoaded
    );
    Ok(())
}

#[tokio::test]
async fn reset_in_clears_work_records_event_once_and_returns_prior_status() -> Result<()> {
    let db = database().await;
    let store = JobStore::new(db.clone());
    let id = store.submit(&job("reset-op", Some("course"))).await?.id;
    let claimed = store.claim(&id).await?.unwrap();
    assert_eq!(claimed.status, JobStatus::Running);
    assert!(store.put_checkpoint(&id, "k1", &json!({"a": 1})).await?);
    assert!(
        store
            .update_staged(&id, |_| Ok(json!({"draft": "kept"})))
            .await?
    );

    let mut tx = db.begin_write().await?;
    let prev =
        JobStore::reset_in(&mut tx, &id, Some("ended_by_update"), "Preparation reset").await?;
    tx.commit().await?;
    assert_eq!(prev, JobStatus::Running);

    let after = store.get(&id).await?;
    assert_eq!(after.status, JobStatus::Cancelled);
    assert_eq!(after.error_code.as_deref(), Some("ended_by_update"));
    assert_eq!(after.staged_result, StagedResult::None);
    assert!(store.checkpoints_with_prefix(&id, "").await?.is_empty());

    // Calling reset_in again with the same error_code does not append a duplicate event.
    let mut read = db.begin_read().await?;
    let events_before: i64 = sqlx::query_scalar("SELECT count(*) FROM job_events WHERE job_id=?")
        .bind(&id)
        .fetch_one(&mut *read)
        .await?;
    read.commit().await?;

    let mut tx = db.begin_write().await?;
    let second_prev =
        JobStore::reset_in(&mut tx, &id, Some("ended_by_update"), "Preparation reset").await?;
    tx.commit().await?;
    assert_eq!(second_prev, JobStatus::Cancelled);

    let mut read = db.begin_read().await?;
    let events_after: i64 = sqlx::query_scalar("SELECT count(*) FROM job_events WHERE job_id=?")
        .bind(&id)
        .fetch_one(&mut *read)
        .await?;
    read.commit().await?;
    assert_eq!(events_before, events_after);
    Ok(())
}

#[tokio::test]
async fn clear_checkpoints_with_prefix_in_and_set_staged_in_update_selectively() -> Result<()> {
    let db = database().await;
    let store = JobStore::new(db.clone());
    let id = store.submit(&job("strip-op", Some("course"))).await?.id;
    let _ = store.claim(&id).await?.unwrap();
    assert!(store.put_checkpoint(&id, "l1/step", &json!(1)).await?);
    assert!(store.put_checkpoint(&id, "l2/step", &json!(2)).await?);
    assert!(
        store
            .update_staged(&id, |_| Ok(json!({"drafts": {"l1": 1, "l2": 2}})))
            .await?
    );

    let mut tx = db.begin_write().await?;
    let removed = JobStore::clear_checkpoints_with_prefix_in(&mut tx, &id, "l1/").await?;
    JobStore::set_staged_in(&mut tx, &id, Some(&json!({"drafts": {"l2": 2}}))).await?;
    tx.commit().await?;
    assert_eq!(removed, 1);

    assert_eq!(store.checkpoint(&id, "l1/step").await?, None);
    assert_eq!(store.checkpoint(&id, "l2/step").await?, Some(json!(2)));
    assert_eq!(store.staged(&id).await?, Some(json!({"drafts": {"l2": 2}})));

    let mut tx = db.begin_write().await?;
    JobStore::set_staged_in(&mut tx, &id, None).await?;
    tx.commit().await?;
    assert_eq!(store.staged(&id).await?, None);
    assert_eq!(store.get(&id).await?.staged_result, StagedResult::None);
    Ok(())
}

#[tokio::test]
async fn rank_first_in_moves_job_strictly_first_without_drifting_when_already_first() -> Result<()>
{
    let db = database().await;
    let store = JobStore::new(db.clone());
    let first = store.submit_ranked(&job("r1", Some("course")), 0).await?.id;
    let second = store.submit_ranked(&job("r2", Some("course")), 1).await?.id;
    let third = store.submit_ranked(&job("r3", Some("course")), 2).await?.id;
    let _other_subject = store
        .submit_ranked(&job("r4", Some("other")), -10)
        .await?
        .id;

    let mut tx = db.begin_write().await?;
    let promoted = JobStore::rank_first_in(&mut tx, &third).await?;
    tx.commit().await?;
    assert_eq!(promoted, -1);

    // Calling again when already strictly first keeps -1.
    let mut tx = db.begin_write().await?;
    let stayed = JobStore::rank_first_in(&mut tx, &third).await?;
    tx.commit().await?;
    assert_eq!(stayed, -1);

    let due: Vec<String> = store
        .due(KIND)
        .await?
        .into_iter()
        .filter(|j| j.subject_id.as_deref() == Some("course"))
        .map(|j| j.id)
        .collect();
    assert_eq!(due, vec![third, first, second]);
    Ok(())
}

#[tokio::test]
async fn fail_and_defer_preserve_multiline_diagnostics_past_2000_chars_up_to_64_kib_guard(
) -> Result<()> {
    let db = database().await;
    let store = JobStore::new(db);

    let stacktrace = "frame: compiler diagnostic line\n".repeat(400);
    assert!(stacktrace.chars().count() > 10_000 && stacktrace.chars().count() < ERROR_LIMIT);

    let id = store.submit(&job("diag-op", Some("course"))).await?.id;
    let _ = store.claim(&id).await?.unwrap();
    assert!(
        store
            .defer(
                &id,
                &Deferral {
                    code: "transient".into(),
                    message: stacktrace.clone(),
                    progress_message: "Retrying".into(),
                    activity: None,
                },
                Backoff {
                    initial: std::time::Duration::ZERO,
                    max: std::time::Duration::ZERO,
                },
            )
            .await?
    );
    assert_eq!(
        store.get(&id).await?.error_message.as_deref(),
        Some(stacktrace.as_str())
    );

    let _ = store.claim(&id).await?.unwrap();
    let runaway = "e".repeat(ERROR_LIMIT + 500);
    assert!(store.fail(&id, "fatal", &runaway).await?);
    assert_eq!(
        store
            .get(&id)
            .await?
            .error_message
            .as_deref()
            .map(|m| m.chars().count()),
        Some(ERROR_LIMIT)
    );
    Ok(())
}
