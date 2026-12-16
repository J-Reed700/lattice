//! Real PostgreSQL contract tests. Each test gets an isolated sqlx test database.
//! Run with DATABASE_URL set and `cargo test --test sync_persistence -- --ignored`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::panic
)]
use lattice_sync::{
    error::AppError,
    persistence::{db::Database, sync_repository::PgSyncRepository},
    sync::{
        repository::SyncRepository,
        types::{PushChange, SyncAction},
    },
};
use sqlx::PgPool;
use uuid::Uuid;

fn change(path: &str) -> PushChange {
    PushChange {
        client_op_id: Uuid::new_v4(),
        action: SyncAction::Create,
        path: path.into(),
        title: Some("Title".into()),
        content: Some("content".into()),
        content_hash: None,
        base_version: Some(0),
    }
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn conflict_replay_uses_its_identity_index(pool: PgPool) {
    sqlx::query(
        "INSERT INTO conflicts (user_id,path)
         SELECT 42,'note-' || n || '.md' FROM generate_series(1,10000) n",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("ANALYZE conflicts")
        .execute(&pool)
        .await
        .unwrap();
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT id,path,server_version,incoming_base_version,status,created_at,resolved_at
         FROM conflicts WHERE user_id=$1 AND server_op_seq=$2
           AND incoming_device_id=$3 AND incoming_client_op_id=$4",
    )
    .bind(42_i64)
    .bind(1_i64)
    .bind(1_i64)
    .bind(Uuid::nil())
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.contains("idx_conflicts_replay")),
        "{plan:?}"
    );
}
async fn device(repo: &PgSyncRepository, user: i64) -> Uuid {
    let id = Uuid::new_v4();
    repo.upsert_device(user, id, "test".into()).await.unwrap();
    id
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn pull_cursors_skip_own_history_without_skipping_another_devices_page(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool));
    let first = device(&repo, 42).await;
    let second = device(&repo, 42).await;
    let outsider = device(&repo, 43).await;
    repo.push_changes(42, first, vec![change("first.md")])
        .await
        .unwrap();
    repo.push_changes(42, second, vec![change("second.md"), change("third.md")])
        .await
        .unwrap();
    let latest = repo
        .push_changes(42, first, vec![change("fourth.md")])
        .await
        .unwrap();
    repo.push_changes(43, outsider, vec![change("private.md")])
        .await
        .unwrap();
    let page = repo.pull_changes(42, first, 0, 1).await.unwrap();
    assert_eq!(page.changes.len(), 1);
    assert_eq!(page.changes[0].path, "second.md");
    assert_eq!(page.next_seq, page.changes[0].seq);
    assert!(page.next_seq < latest.high_watermark_seq);
    let last = repo
        .pull_changes(42, first, page.next_seq, 2)
        .await
        .unwrap();
    assert_eq!(last.changes.len(), 1);
    assert_eq!(last.changes[0].path, "third.md");
    assert_eq!(last.next_seq, latest.high_watermark_seq);
    let idle = repo
        .pull_changes(42, first, last.next_seq, 2)
        .await
        .unwrap();
    assert!(idle.changes.is_empty());
    assert_eq!(idle.next_seq, last.next_seq);
    let own_only = repo.pull_changes(43, outsider, 0, 1).await.unwrap();
    assert!(own_only.changes.is_empty());
    assert!(own_only.next_seq > last.next_seq);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn retry_is_idempotent_and_pull_is_tenant_scoped(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    let reader = device(&repo, 42).await;
    let outsider = device(&repo, 43).await;
    let op = change("note.md");
    let first = repo
        .push_changes(42, writer, vec![op.clone()])
        .await
        .unwrap();
    let retry = repo.push_changes(42, writer, vec![op]).await.unwrap();
    assert_eq!(retry.high_watermark_seq, first.high_watermark_seq);
    assert_eq!(
        repo.pull_changes(42, reader, 0, 100)
            .await
            .unwrap()
            .changes
            .len(),
        1
    );
    assert!(
        repo.pull_changes(43, outsider, 0, 100)
            .await
            .unwrap()
            .changes
            .is_empty()
    );
    assert!(matches!(
        repo.get_device(43, writer).await,
        Err(AppError::NotFound(_))
    ));
    let version: i64 = sqlx::query_scalar(
        "SELECT version FROM document_heads WHERE user_id=42 AND path='note.md'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(version, 1);
    assert_eq!(
        repo.ack_checkpoint(42, reader, first.high_watermark_seq)
            .await
            .unwrap()
            .last_acked_seq,
        first.high_watermark_seq
    );
    assert_eq!(
        repo.ack_checkpoint(42, reader, 0)
            .await
            .unwrap()
            .last_acked_seq,
        first.high_watermark_seq
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn failed_batch_rolls_back_operations_and_heads(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    let valid = change("valid.md");
    let mut invalid = change("invalid.md");
    invalid.content_hash = Some("x".repeat(65));
    assert!(
        repo.push_changes(42, writer, vec![valid.clone(), invalid])
            .await
            .is_err()
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_ops")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_heads")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(
        repo.push_changes(42, writer, vec![valid])
            .await
            .unwrap()
            .accepted_paths,
        vec!["valid.md"]
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn concurrent_first_writes_preserve_optimistic_conflict_detection(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let first_device = device(&repo, 42).await;
    let second_device = device(&repo, 42).await;
    // Widen the empty-head race; row locks alone cannot lock a row that is absent.
    sqlx::raw_sql("CREATE FUNCTION slow_head_insert() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.1); RETURN NEW; END $$;
        CREATE TRIGGER slow_head BEFORE INSERT ON document_heads FOR EACH ROW EXECUTE FUNCTION slow_head_insert();")
        .execute(&pool).await.unwrap();
    let (a, b) = tokio::join!(
        repo.push_changes(42, first_device, vec![change("same.md")]),
        repo.push_changes(42, second_device, vec![change("same.md")])
    );
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.accepted_paths.len() + b.accepted_paths.len(), 1);
    assert_eq!(a.conflicts.len() + b.conflicts.len(), 1);
    let version: i64 =
        sqlx::query_scalar("SELECT version FROM document_heads WHERE path='same.md'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(version, 1);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn retry_preserves_conflict_after_head_advances(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    repo.push_changes(42, writer, vec![change("note.md")])
        .await
        .unwrap();
    let stale = change("note.md");
    let first = repo
        .push_changes(42, writer, vec![stale.clone()])
        .await
        .unwrap();
    assert!(first.accepted_paths.is_empty());
    assert_eq!(first.conflicts.len(), 1);
    let mut update = change("note.md");
    update.action = SyncAction::Update;
    update.base_version = Some(1);
    let latest = repo.push_changes(42, writer, vec![update]).await.unwrap();
    let replay = repo.push_changes(42, writer, vec![stale]).await.unwrap();
    assert!(replay.accepted_paths.is_empty());
    assert_eq!(replay.conflicts.len(), 1);
    assert_eq!(replay.conflicts[0].id, first.conflicts[0].id);
    assert_eq!(replay.conflicts[0].server_version, Some(1));
    assert_eq!(replay.high_watermark_seq, latest.high_watermark_seq);
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM document_ops), (SELECT count(*) FROM conflicts), (SELECT count(*) FROM outbox)",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (3, 1, 2));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn reused_operation_id_rejects_changed_payload_and_rolls_back_batch(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 42).await;
    let original = change("note.md");
    repo.push_changes(42, writer, vec![original.clone()])
        .await
        .unwrap();
    for field in 0..6 {
        let mut changed = original.clone();
        match field {
            0 => changed.action = SyncAction::Delete,
            1 => changed.path = "other.md".into(),
            2 => changed.title = None,
            3 => changed.content = Some("changed".into()),
            4 => changed.content_hash = Some("abc".into()),
            _ => changed.base_version = Some(1),
        }
        let result = repo
            .push_changes(42, writer, vec![change("rollback.md"), changed])
            .await;
        assert!(
            matches!(result, Err(AppError::Conflict(_))),
            "field {field}"
        );
    }
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM document_ops), (SELECT count(*) FROM document_heads), (SELECT count(*) FROM outbox)",
    ).fetch_one(&pool).await.unwrap();
    assert_eq!(counts, (1, 1, 1));
}
