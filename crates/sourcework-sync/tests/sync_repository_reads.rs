//! Real PostgreSQL contract tests for pulling, conflicts, status and device
//! registration. Each test gets an isolated sqlx test database.
//! Run with DATABASE_URL set and
//! `cargo test --test sync_repository_reads -- --ignored`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::unwrap_in_result,
    clippy::indexing_slicing,
    clippy::panic
)]
use sourcework_sync::{
    error::AppError,
    persistence::{db::Database, sync_repository::PgSyncRepository},
    sync::{
        repository::{PullChangesParams, SyncRepository},
        types::{ConflictCursor, ConflictResolution, ConflictStatus, PushChange, SyncAction},
    },
};
use sqlx::PgPool;
use uuid::Uuid;

fn create(path: &str) -> PushChange {
    PushChange {
        client_op_id: Uuid::now_v7(),
        action: SyncAction::Create,
        path: path.into(),
        title: Some("Field notes".into()),
        content: Some("Observed three herons at dawn.".into()),
        content_hash: None,
        base_version: Some(0),
        envelope: None,
    }
}

async fn device(repo: &PgSyncRepository, user: i64, name: &str) -> Uuid {
    let id = Uuid::now_v7();
    repo.upsert_device(user, id, name.into()).await.unwrap();
    id
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn pull_pages_by_sequence_and_skips_the_readers_own_writes(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 7, "laptop").await;
    let reader = device(&repo, 7, "phone").await;
    let pushed = repo
        .push_changes(
            7,
            writer,
            vec![create("a.md"), create("b.md"), create("c.md")],
        )
        .await
        .unwrap();
    assert_eq!(pushed.accepted_paths.len(), 3);

    let first = repo.pull_changes(7, reader, 0, 2).await.unwrap();
    let paths: Vec<_> = first.changes.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, vec!["a.md", "b.md"]);
    assert!(first.changes[0].seq < first.changes[1].seq);
    assert_eq!(first.next_seq, first.changes[1].seq);

    let second = repo
        .pull_changes(7, reader, first.next_seq, 2)
        .await
        .unwrap();
    assert_eq!(second.changes.len(), 1);
    assert_eq!(second.changes[0].path, "c.md");
    assert_eq!(second.next_seq, pushed.high_watermark_seq);

    let drained = repo
        .pull_changes(7, reader, second.next_seq, 2)
        .await
        .unwrap();
    assert!(drained.changes.is_empty());
    assert_eq!(
        drained.next_seq, second.next_seq,
        "an empty page keeps the cursor"
    );

    let own = repo.pull_changes(7, writer, 0, 100).await.unwrap();
    assert!(
        own.changes.is_empty(),
        "a device never pulls its own writes"
    );

    let stranger = Uuid::now_v7();
    assert!(matches!(
        repo.pull_changes(7, stranger, 0, 100).await,
        Err(AppError::NotFound(_))
    ));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn conflicts_show_in_pull_and_status_until_resolved(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 9, "desktop").await;
    let reader = device(&repo, 9, "tablet").await;
    let first = repo
        .push_changes(9, writer, vec![create("herons.md")])
        .await
        .unwrap();
    let stale = repo
        .push_changes(9, writer, vec![create("herons.md")])
        .await
        .unwrap();
    assert_eq!(stale.conflicts.len(), 1);
    let conflict_id = stale.conflicts[0].id;

    let pulled = repo.pull_changes(9, reader, 0, 100).await.unwrap();
    assert_eq!(
        pulled.changes.len(),
        1,
        "conflicting rejected ops must not be returned as committed changes"
    );
    assert_eq!(pulled.changes[0].path, "herons.md");
    assert_eq!(pulled.changes[0].applied_version, Some(1));
    assert_eq!(pulled.conflicts.len(), 1);
    assert!(matches!(
        pulled.conflicts[0].status,
        ConflictStatus::Pending
    ));

    let status = repo.get_status(9, reader).await.unwrap();
    assert_eq!(status.device_id, reader);
    assert_eq!(status.last_acked_seq, 0);
    assert_eq!(status.pending_conflicts, 1);
    assert_eq!(status.synced_documents, 1);
    assert_eq!(status.server_high_watermark_seq, stale.high_watermark_seq);

    assert!(matches!(
        repo.resolve_conflict(
            10,
            writer,
            conflict_id,
            ConflictResolution::ResolvedLocal,
            None,
            None
        )
        .await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.resolve_conflict(
            9,
            writer,
            conflict_id + 1_000,
            ConflictResolution::ResolvedLocal,
            None,
            None
        )
        .await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.resolve_conflict(
            9,
            Uuid::now_v7(),
            conflict_id,
            ConflictResolution::ResolvedLocal,
            None,
            None
        )
        .await,
        Err(AppError::NotFound(_))
    ));
    repo.resolve_conflict(
        9,
        writer,
        conflict_id,
        ConflictResolution::ResolvedMerge,
        Some("Observed three herons and an egret.".into()),
        None,
    )
    .await
    .unwrap();
    // Already-resolved conflicts must be rejected cleanly instead of overwritten.
    assert!(matches!(
        repo.resolve_conflict(
            9,
            writer,
            conflict_id,
            ConflictResolution::ResolvedRemote,
            None,
            None
        )
        .await,
        Err(AppError::Conflict(_))
    ));
    let (stored_status, merged): (String, Option<String>) =
        sqlx::query_as("SELECT status::text, resolution_content FROM conflicts WHERE id = $1")
            .bind(conflict_id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored_status, "resolved_merge");
    assert_eq!(
        merged.as_deref(),
        Some("Observed three herons and an egret.")
    );
    let (head_version, head_content, head_hash): (i64, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT version, content, content_hash FROM document_heads \
             WHERE user_id = 9 AND path = 'herons.md'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(head_version, 2);
    assert_eq!(
        head_content.as_deref(),
        Some("Observed three herons and an egret.")
    );
    assert!(
        head_hash.as_ref().is_some_and(|h| h.len() == 64),
        "resolved merge must compute a 64-hex SHA-256 content_hash"
    );

    let after_resolve = repo.pull_changes(9, reader, 0, 100).await.unwrap();
    assert!(after_resolve.conflicts.is_empty());
    assert_eq!(
        after_resolve.changes.len(),
        2,
        "other devices must pull the resolved merge operation"
    );
    assert_eq!(after_resolve.changes[1].applied_version, Some(2));
    assert_eq!(
        after_resolve.changes[1].content.as_deref(),
        Some("Observed three herons and an egret.")
    );
    let outbox_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM outbox WHERE key = '9:herons.md'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        outbox_count, 2,
        "initial create and conflict merge must each emit an outbox event"
    );

    repo.ack_checkpoint(9, reader, first.high_watermark_seq)
        .await
        .unwrap();
    let status = repo.get_status(9, reader).await.unwrap();
    assert_eq!(status.pending_conflicts, 0);
    assert_eq!(status.last_acked_seq, first.high_watermark_seq);
    assert!(matches!(
        repo.get_status(9, Uuid::now_v7()).await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.ack_checkpoint(9, Uuid::now_v7(), 1).await,
        Err(AppError::NotFound(_))
    ));
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn registering_a_device_again_renames_it_in_place(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let uuid = Uuid::now_v7();
    let first = repo
        .upsert_device(5, uuid, "kitchen tablet".into())
        .await
        .unwrap();
    let again = repo
        .upsert_device(5, uuid, "garden tablet".into())
        .await
        .unwrap();
    assert_eq!(again.id, first.id);
    assert_eq!(again.device_name, "garden tablet");
    assert_eq!(again.created_at, first.created_at);
    assert_eq!(
        repo.get_device(5, uuid).await.unwrap().device_name,
        "garden tablet"
    );

    let other_user = repo
        .upsert_device(6, uuid, "kitchen tablet".into())
        .await
        .unwrap();
    assert_ne!(other_user.id, first.id, "devices are scoped to their user");
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn pull_paginates_all_pending_conflicts_via_keyset_cursor_oldest_first(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool));
    let writer = device(&repo, 11, "desktop").await;
    let reader = device(&repo, 11, "tablet").await;

    let initial: Vec<PushChange> = (0..205)
        .map(|idx| create(&format!("note-{idx:03}.md")))
        .collect();
    let seeded = repo.push_changes(11, writer, initial).await.unwrap();
    assert_eq!(seeded.accepted_paths.len(), 205);

    let conflicting: Vec<PushChange> = (0..205)
        .map(|idx| create(&format!("note-{idx:03}.md")))
        .collect();
    let stale = repo.push_changes(11, writer, conflicting).await.unwrap();
    assert_eq!(stale.conflicts.len(), 205);

    // Page 1 returns 200 conflicts + opaque keyset next_cursor.
    let page1 = repo.pull_changes(11, reader, 0, 50).await.unwrap();
    assert_eq!(page1.conflicts.len(), 200);
    assert_eq!(page1.conflicts[0].path, "note-000.md");
    assert_eq!(page1.conflicts[199].path, "note-199.md");
    let cursor = ConflictCursor::decode(page1.next_cursor.as_deref().unwrap()).unwrap();

    // Page 2 resumes cleanly after (created_at, id) and drains all remaining conflicts.
    let page2 = repo
        .pull_changes_page(PullChangesParams {
            user_id: 11,
            device_id: reader,
            since_seq: page1.next_seq,
            limit: 50,
            conflict_cursor: Some(cursor),
            conflict_limit: 200,
        })
        .await
        .unwrap();
    assert_eq!(page2.conflicts.len(), 5);
    assert_eq!(page2.conflicts[0].path, "note-200.md");
    assert_eq!(page2.conflicts[4].path, "note-204.md");
    assert!(page2.next_cursor.is_none());

    // Dedicated list_pending_conflicts traverses the exact same 205 items with custom page size.
    let mut collected = Vec::new();
    let mut next: Option<ConflictCursor> = None;
    loop {
        let page = repo.list_pending_conflicts(11, next, 75).await.unwrap();
        collected.extend(page.conflicts.into_iter().map(|c| c.path));
        match page.next_cursor {
            Some(encoded) => next = Some(ConflictCursor::decode(&encoded).unwrap()),
            None => break,
        }
    }
    assert_eq!(collected.len(), 205);
    assert_eq!(collected[0], "note-000.md");
    assert_eq!(collected[204], "note-204.md");
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn conflict_keyset_pagination_uses_status_listing_index(pool: PgPool) {
    sqlx::query(
        "INSERT INTO conflicts (user_id, path, status)
         SELECT 42, 'note-' || n || '.md', 'pending' FROM generate_series(1, 10000) n",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("ANALYZE conflicts")
        .execute(&pool)
        .await
        .unwrap();
    let plan: Vec<String> = sqlx::query_scalar(
        "EXPLAIN SELECT id, path, server_version, incoming_base_version, status::text, created_at, resolved_at
         FROM conflicts
         WHERE user_id = $1
           AND status = 'pending'
           AND (created_at, id) > ($2, $3)
         ORDER BY created_at ASC, id ASC
         LIMIT $4",
    )
    .bind(42_i64)
    .bind(chrono::Utc::now())
    .bind(500_i64)
    .bind(50_i64)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert!(
        plan.iter()
            .any(|line| line.contains("idx_conflicts_user_status")),
        "{plan:?}"
    );
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn resolve_conflict_propagates_resolved_local_and_preserves_head_on_resolved_remote(
    pool: PgPool,
) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 12, "desktop").await;
    let reader = device(&repo, 12, "laptop").await;

    // 1. Seed `local-win.md` at v1, then trigger a conflict with different incoming content.
    repo.push_changes(12, writer, vec![create("local-win.md")])
        .await
        .unwrap();
    let mut incoming_local = create("local-win.md");
    incoming_local.action = SyncAction::Update;
    incoming_local.content = Some("Local branch wins.".into());
    incoming_local.base_version = Some(0);
    let stale_local = repo
        .push_changes(12, writer, vec![incoming_local])
        .await
        .unwrap();
    assert_eq!(stale_local.conflicts.len(), 1);
    let local_conflict_id = stale_local.conflicts[0].id;

    // Resolving as `ResolvedLocal` applies the incoming op to head, appends an
    // applied `document_ops` row, and queues an outbox event.
    repo.resolve_conflict(
        12,
        writer,
        local_conflict_id,
        ConflictResolution::ResolvedLocal,
        None,
        None,
    )
    .await
    .unwrap();
    let (head_ver, head_body): (i64, Option<String>) = sqlx::query_as(
        "SELECT version, content FROM document_heads WHERE user_id = 12 AND path = 'local-win.md'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(head_ver, 2);
    assert_eq!(head_body.as_deref(), Some("Local branch wins."));
    let pulled = repo.pull_changes(12, reader, 0, 100).await.unwrap();
    assert_eq!(pulled.changes.len(), 2);
    assert_eq!(pulled.changes[1].applied_version, Some(2));
    assert_eq!(
        pulled.changes[1].content.as_deref(),
        Some("Local branch wins.")
    );
    let local_outbox: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM outbox WHERE key = '12:local-win.md'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(local_outbox, 2);

    // 2. Seed `remote-win.md` at v1, trigger a conflict, and resolve as `ResolvedRemote`.
    repo.push_changes(12, writer, vec![create("remote-win.md")])
        .await
        .unwrap();
    let mut incoming_remote = create("remote-win.md");
    incoming_remote.content = Some("Discarded local write.".into());
    let stale_remote = repo
        .push_changes(12, writer, vec![incoming_remote])
        .await
        .unwrap();
    assert_eq!(stale_remote.conflicts.len(), 1);
    let remote_conflict_id = stale_remote.conflicts[0].id;

    repo.resolve_conflict(
        12,
        writer,
        remote_conflict_id,
        ConflictResolution::ResolvedRemote,
        None,
        None,
    )
    .await
    .unwrap();
    let (remote_ver, remote_body): (i64, Option<String>) = sqlx::query_as(
        "SELECT version, content FROM document_heads WHERE user_id = 12 AND path = 'remote-win.md'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(remote_ver, 1);
    assert_eq!(
        remote_body.as_deref(),
        Some("Observed three herons at dawn.")
    );
    let remote_outbox: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM outbox WHERE key = '12:remote-win.md'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(remote_outbox, 1);
}

#[sqlx::test(migrations = "./migrations")]
#[ignore = "requires a disposable PostgreSQL DATABASE_URL"]
async fn a_resolution_never_replaces_an_edit_its_author_has_not_seen(pool: PgPool) {
    let repo = PgSyncRepository::new(Database::from(pool.clone()));
    let writer = device(&repo, 13, "desktop").await;
    repo.push_changes(13, writer, vec![create("herons.md")])
        .await
        .unwrap();
    let mut stale = create("herons.md");
    stale.content = Some("Written offline.".into());
    let conflicts = repo
        .push_changes(13, writer, vec![stale])
        .await
        .unwrap()
        .conflicts;
    assert_eq!(conflicts[0].server_version, Some(1));

    // The document moves on while the conflict waits.
    let mut newer = create("herons.md");
    newer.action = SyncAction::Update;
    newer.content = Some("Edited afterwards.".into());
    newer.base_version = Some(1);
    repo.push_changes(13, writer, vec![newer]).await.unwrap();

    let resolve = |resolution, merged: Option<&str>, head_version| {
        repo.resolve_conflict(
            13,
            writer,
            conflicts[0].id,
            resolution,
            merged.map(str::to_owned),
            head_version,
        )
    };
    let head = || async {
        sqlx::query_as::<_, (i64, Option<String>)>(
            "SELECT version, content FROM document_heads WHERE user_id = 13 AND path = 'herons.md'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    for (resolution, merged) in [
        (ConflictResolution::ResolvedLocal, None),
        (ConflictResolution::ResolvedMerge, Some("Both.")),
    ] {
        assert!(matches!(
            resolve(resolution, merged, None).await,
            Err(AppError::Conflict(_))
        ));
    }
    assert_eq!(head().await, (2, Some("Edited afterwards.".into())));
    assert_eq!(
        repo.get_status(13, writer).await.unwrap().pending_conflicts,
        1,
        "a refused resolution leaves the conflict to be resolved"
    );

    // Resolved again by someone who has read the newer edit.
    resolve(ConflictResolution::ResolvedMerge, Some("Both."), Some(2))
        .await
        .unwrap();
    assert_eq!(head().await, (3, Some("Both.".into())));
}
