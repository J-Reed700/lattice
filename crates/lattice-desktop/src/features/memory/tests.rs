//! Integration tests for `features::memory` and the ledger access behind it:
//! the Memory page's lifecycle, who a restored memory is shared with, how
//! inherited scopes are listed and counted, and what the Hub is told.

use crate::features::memory::commands;
use crate::features::memory::dto::{
    MemoryBulkCommandRequestDto, MemoryBulkCommandResultDto, MemoryCatalogItemDto,
    MemoryCatalogRequestDto, MemoryCommandRequestDto, MemoryCreateRequestDto,
};
use async_trait::async_trait;
use lattice_core::application::ports::{
    HubSpokeTriggerPort, MemoryRevisionForwardKind, NoopHubSpokeTrigger,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use sqlx::SqlitePool;
use std::collections::HashSet;
use std::sync::Mutex;

mod bulk;
mod corrections;

/// Records what the ledger changes would send to a Hub.
#[derive(Default)]
struct RecordingHub {
    calls: Mutex<Vec<String>>,
}

impl RecordingHub {
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.calls.lock().unwrap())
    }
}

#[async_trait]
impl HubSpokeTriggerPort for RecordingHub {
    async fn on_documents_assigned_to_space(&self, _space_id: &str, _document_ids: &[String]) {}

    async fn on_memory_committed(&self, memory_item_id: &str) {
        self.calls
            .lock()
            .unwrap()
            .push(format!("committed {memory_item_id}"));
    }

    async fn on_memory_revised(
        &self,
        target_memory_id: &str,
        kind: MemoryRevisionForwardKind,
        replacement_memory_id: Option<&str>,
        replacement_text: Option<&str>,
    ) {
        self.calls.lock().unwrap().push(format!(
            "{kind:?} {target_memory_id} {} {}",
            replacement_memory_id.unwrap_or("-"),
            replacement_text.unwrap_or("-")
        ));
    }
}

async fn setup() -> (Database, SqlitePool) {
    let pool = migrated_in_memory().await.unwrap();
    (Database::new(pool.clone()), pool)
}

async fn insert_space(pool: &SqlitePool, id: &str, name: &str, sensitivity: &str) {
    sqlx::query(
        "INSERT INTO conversation_spaces (id, name, sensitivity, created_at, updated_at) \
         VALUES (?, ?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(id)
    .bind(name)
    .bind(sensitivity)
    .execute(pool)
    .await
    .unwrap();
}

/// A chat in `space_id` whose memories are ready to use.
async fn insert_chat(pool: &SqlitePool, id: &str, space_id: &str) {
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, ?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(id)
    .bind(id)
    .bind(space_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO conversation_memory_state (conversation_id) VALUES (?)")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

/// A memory learned in a chat, with no scope of its own.
async fn insert_chat_memory(pool: &SqlitePool, id: &str, conversation_id: &str, kind: &str) {
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, \
             created_at, updated_at) \
         VALUES (?, ?, ?, ?, 1, 1, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(id)
    .bind(conversation_id)
    .bind(kind)
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
}

async fn create(db: &Database, text: &str, scope: &str, space_id: Option<&str>) -> String {
    commands::memory_create_impl(
        db,
        &NoopHubSpokeTrigger,
        MemoryCreateRequestDto {
            text: text.into(),
            kind: "preference".into(),
            scope: scope.into(),
            space_id: space_id.map(str::to_owned),
            valid_from: None,
            valid_until: None,
        },
    )
    .await
    .unwrap()
    .item_id
}

fn command(action: &str, memory_id: &str) -> MemoryCommandRequestDto {
    MemoryCommandRequestDto {
        action: action.into(),
        memory_id: memory_id.into(),
        text: None,
        scope: None,
        space_id: None,
        valid_from: None,
        valid_until: None,
    }
}

async fn apply(db: &Database, action: &str, memory_id: &str) -> Result<String> {
    commands::memory_apply_command_impl(db, &NoopHubSpokeTrigger, command(action, memory_id))
        .await
        .map(|result| result.item_id)
}

async fn set_scope(db: &Database, memory_id: &str, scope: &str, space_id: Option<&str>) {
    let mut request = command("scope", memory_id);
    request.scope = Some(scope.into());
    request.space_id = space_id.map(str::to_owned);
    commands::memory_apply_command_impl(db, &NoopHubSpokeTrigger, request)
        .await
        .unwrap();
}

async fn bulk(
    db: &Database,
    hub: &dyn HubSpokeTriggerPort,
    action: &str,
    ids: &[&str],
) -> MemoryBulkCommandResultDto {
    commands::memory_bulk_command_impl(
        db,
        hub,
        MemoryBulkCommandRequestDto {
            action: action.into(),
            memory_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            scope: None,
            space_id: None,
        },
    )
    .await
    .unwrap()
}

async fn item(db: &Database, memory_id: &str) -> MemoryCatalogItemDto {
    commands::memory_get_detail_impl(db, memory_id.to_owned())
        .await
        .unwrap()
        .item
}

/// Who can read a memory: its scope and the space it is shared with.
async fn audience(db: &Database, memory_id: &str) -> (String, Option<String>) {
    let item = item(db, memory_id).await;
    (item.scope, item.space_id)
}

fn shared_with(scope: &str, space_id: Option<&str>) -> (String, Option<String>) {
    (scope.to_owned(), space_id.map(str::to_owned))
}

async fn list_ids(db: &Database, request: MemoryCatalogRequestDto) -> HashSet<String> {
    commands::memory_list_catalog_impl(db, Some(request))
        .await
        .unwrap()
        .items
        .into_iter()
        .map(|item| item.id)
        .collect()
}

fn ids(expected: &[&str]) -> HashSet<String> {
    expected.iter().map(|id| (*id).to_owned()).collect()
}

/// Links a memory to the Hub it was pulled from.
async fn mark_pulled(pool: &SqlitePool, memory_id: &str, withdrawn: bool) {
    sqlx::query(
        "INSERT INTO hub_pulled_memories \
            (hub_instance_id, remote_memory_id, local_memory_id, last_synced_at, withdrawn_by_hub) \
         VALUES ('inst_hub', ?, ?, '2026-12-01T00:00:00Z', ?)",
    )
    .bind(format!("remote_{memory_id}"))
    .bind(memory_id)
    .bind(withdrawn)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn standalone_create_marks_system_ledger_and_supports_full_lifecycle() {
    let (db, pool) = setup().await;
    let hub = RecordingHub::default();
    insert_space(&pool, "sp_work", "Work", "sensitive").await;

    let created = commands::memory_create_impl(
        &db,
        &hub,
        MemoryCreateRequestDto {
            text: "Prefer strict Rust clippy lints".into(),
            kind: "preference".into(),
            scope: "space".into(),
            space_id: Some("sp_work".into()),
            valid_from: None,
            valid_until: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        hub.take(),
        vec![format!("committed {}", created.item_id)],
        "a new memory is offered to the Hub"
    );

    // Anchor conversation must be tagged as system ledger so Chat sidebar hides it.
    let is_sys: i64 = sqlx::query_scalar(
        "SELECT is_system_ledger FROM conversations WHERE id = 'manual_memory:sp_work'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(is_sys, 1);

    // Detail resolves exact evidence quote and initial 1-item revision chain.
    let detail = commands::memory_get_detail_impl(&db, created.item_id.clone())
        .await
        .unwrap();
    assert_eq!(detail.item.origin, "manual");
    assert_eq!(detail.item.scope, "space");
    assert_eq!(detail.item.space_id.as_deref(), Some("sp_work"));
    assert_eq!(detail.item.space_sensitivity, "sensitive");
    assert_eq!(detail.item.evidence.len(), 1);
    assert_eq!(
        detail.item.evidence[0].text.as_deref(),
        Some("Prefer strict Rust clippy lints")
    );
    assert_eq!(detail.revisions.len(), 1);

    // Correct supersedes the original item and builds a 2-revision chain.
    let corrected = commands::memory_apply_command_impl(
        &db,
        &hub,
        MemoryCommandRequestDto {
            action: "correct".into(),
            memory_id: created.item_id.clone(),
            text: Some("Prefer strict Rust clippy lints with -D warnings".into()),
            scope: None,
            space_id: None,
            valid_from: None,
            valid_until: None,
        },
    )
    .await
    .unwrap();
    assert_ne!(corrected.item_id, created.item_id);
    assert_eq!(
        hub.take(),
        vec![format!(
            "Correct {} {} Prefer strict Rust clippy lints with -D warnings",
            created.item_id, corrected.item_id
        )]
    );

    let chain = commands::memory_get_detail_impl(&db, corrected.item_id.clone())
        .await
        .unwrap();
    assert_eq!(chain.revisions.len(), 2);
    assert_eq!(chain.revisions[0].id, corrected.item_id);
    assert_eq!(chain.revisions[1].id, created.item_id);
    assert_eq!(chain.revisions[1].state, "superseded");

    // Forget -> Restore round-trip removes suppression and re-activates the item.
    commands::memory_apply_command_impl(
        &db,
        &hub,
        MemoryCommandRequestDto {
            action: "forget".into(),
            memory_id: corrected.item_id.clone(),
            text: None,
            scope: None,
            space_id: None,
            valid_from: None,
            valid_until: None,
        },
    )
    .await
    .unwrap();

    let supp_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_suppressions")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(supp_count, 1);

    commands::memory_apply_command_impl(
        &db,
        &hub,
        MemoryCommandRequestDto {
            action: "restore".into(),
            memory_id: corrected.item_id.clone(),
            text: None,
            scope: None,
            space_id: None,
            valid_from: None,
            valid_until: None,
        },
    )
    .await
    .unwrap();

    let supp_after: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM conversation_memory_suppressions")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(supp_after, 0);

    let restored = commands::memory_get_detail_impl(&db, corrected.item_id.clone())
        .await
        .unwrap();
    assert_eq!(restored.item.state, "active");
    assert!(!restored.item.forgotten);
}

#[tokio::test]
async fn catalog_keyset_pagination_unicode_search_and_bulk_actions() {
    let (db, _pool) = setup().await;
    let hub = RecordingHub::default();
    let mut ids = Vec::new();
    for text in [
        "Übersicht notes for quarterly planning",
        "Café preference: oat milk cortado",
        "Always run cargo fmt before pushing",
        "Keep API responses under 200ms",
        "Never commit .env files",
    ] {
        let res = commands::memory_create_impl(
            &db,
            &hub,
            MemoryCreateRequestDto {
                text: text.into(),
                kind: "user_fact".into(),
                scope: "personal".into(),
                space_id: None,
                valid_from: None,
                valid_until: None,
            },
        )
        .await
        .unwrap();
        ids.push(res.item_id);
    }

    // Keyset pagination across all 5 items with page_size = 2 -> zero duplicates, zero gaps.
    let mut seen = HashSet::new();
    let mut cursor: Option<String> = None;
    loop {
        let page = commands::memory_list_catalog_impl(
            &db,
            Some(MemoryCatalogRequestDto {
                page_size: Some(2),
                cursor: cursor.clone(),
                ..Default::default()
            }),
        )
        .await
        .unwrap();
        for item in &page.items {
            assert!(seen.insert(item.id.clone()), "duplicate item across pages");
        }
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen.len(), 5);

    // Unicode case-insensitive search ("übersicht" finds "Übersicht").
    let unicode_hits = commands::memory_list_catalog_impl(
        &db,
        Some(MemoryCatalogRequestDto {
            text: Some("übersicht".into()),
            ..Default::default()
        }),
    )
    .await
    .unwrap();
    assert_eq!(unicode_hits.items.len(), 1);
    assert!(unicode_hits.items[0].label.contains("Übersicht"));

    // Bulk forget skips nonexistent IDs cleanly.
    let bulk = commands::memory_bulk_command_impl(
        &db,
        &hub,
        MemoryBulkCommandRequestDto {
            action: "forget".into(),
            memory_ids: vec![ids[0].clone(), ids[1].clone(), "missing_id".into()],
            scope: None,
            space_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(bulk.updated_count, 2);
    assert_eq!(bulk.skipped_ids, vec!["missing_id".to_owned()]);

    // Summary counts reflect 3 active personal and 2 archived/forgotten.
    let counts = commands::memory_get_summary_counts_impl(&db).await.unwrap();
    assert_eq!(counts.active, 3);
    assert_eq!(counts.personal, 3);
    assert_eq!(counts.archived, 2);
}

#[tokio::test]
async fn restore_returns_a_memory_to_the_audience_it_had() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_chat(&pool, "chat", "sp_work").await;

    let personal = create(&db, "Drinks oat milk", "personal", None).await;
    let space = create(&db, "Reviews on Fridays", "space", Some("sp_work")).await;
    insert_chat_memory(&pool, "private", "chat", "preference").await;
    set_scope(&db, "private", "conversation", None).await;
    insert_chat_memory(&pool, "inherited", "chat", "preference").await;

    for (id, expected) in [
        (personal.as_str(), shared_with("personal", None)),
        (space.as_str(), shared_with("space", Some("sp_work"))),
        ("private", shared_with("conversation", None)),
        ("inherited", shared_with("space", Some("sp_work"))),
    ] {
        assert_eq!(audience(&db, id).await, expected);
        apply(&db, "forget", id).await.unwrap();
        assert_eq!(
            audience(&db, id).await,
            shared_with("conversation", None),
            "a forgotten memory is shared with nobody"
        );
        apply(&db, "restore", id).await.unwrap();
        assert_eq!(audience(&db, id).await, expected);
        assert!(!item(&db, id).await.forgotten);
    }

    // Still inherited, not frozen to the space it happened to be in.
    let kind: Option<String> = sqlx::query_scalar(
        "SELECT scope_kind FROM conversation_memory_attributes WHERE item_id = 'inherited'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(kind, None);
    let tombstones: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM hub_memory_tombstones WHERE item_id IN ('inherited', ?, ?)",
    )
    .bind(&personal)
    .bind(&space)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        tombstones, 0,
        "spokes must not go on deleting a restored memory"
    );
}

#[tokio::test]
async fn restore_never_widens_who_can_read_a_memory() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;

    // Un-shared from a space, then forgotten: the space must not get it back.
    insert_chat(&pool, "chat", "space_general").await;
    insert_chat_memory(&pool, "unshared", "chat", "preference").await;
    set_scope(&db, "unshared", "space", Some("sp_work")).await;
    set_scope(&db, "unshared", "conversation", None).await;
    apply(&db, "forget", "unshared").await.unwrap();
    apply(&db, "restore", "unshared").await.unwrap();
    assert_eq!(
        audience(&db, "unshared").await,
        shared_with("conversation", None)
    );

    // Its chat moved to another space while it was forgotten.
    insert_chat(&pool, "moving", "sp_work").await;
    insert_chat_memory(&pool, "followed", "moving", "preference").await;
    apply(&db, "forget", "followed").await.unwrap();
    sqlx::query("UPDATE conversations SET space_id = 'space_general' WHERE id = 'moving'")
        .execute(&pool)
        .await
        .unwrap();
    apply(&db, "restore", "followed").await.unwrap();
    assert_eq!(
        audience(&db, "followed").await,
        shared_with("conversation", None)
    );

    // A Hub client may read a personal memory only up to the level of the space
    // its chat is in, so a move opens or closes it.
    insert_space(&pool, "sp_health", "Health", "sensitive").await;
    for (id, from, to, restored_to) in [
        ("opened", "sp_health", "sp_work", "conversation"),
        ("closed", "sp_work", "sp_health", "personal"),
    ] {
        let chat = format!("chat_{id}");
        insert_chat(&pool, &chat, from).await;
        insert_chat_memory(&pool, id, &chat, "preference").await;
        set_scope(&db, id, "personal", None).await;
        apply(&db, "forget", id).await.unwrap();
        sqlx::query("UPDATE conversations SET space_id = ? WHERE id = ?")
            .bind(to)
            .bind(&chat)
            .execute(&pool)
            .await
            .unwrap();
        apply(&db, "restore", id).await.unwrap();
        assert_eq!(
            audience(&db, id).await,
            shared_with(restored_to, None),
            "{id}"
        );
    }

    // The space was opened to more clients, which asks about the memories in use
    // there and not about a forgotten one.
    for (id, scope) in [
        ("was_personal", Some(("personal", None))),
        ("was_shared", Some(("space", Some("sp_lowered")))),
        ("was_inherited", None),
    ] {
        sqlx::query(
            "INSERT INTO conversation_spaces (id, name, sensitivity) \
             VALUES ('sp_lowered', 'Lowered', 'sensitive') \
             ON CONFLICT(id) DO UPDATE SET sensitivity = 'sensitive'",
        )
        .execute(&pool)
        .await
        .unwrap();
        let chat = format!("chat_{id}");
        insert_chat(&pool, &chat, "sp_lowered").await;
        insert_chat_memory(&pool, id, &chat, "preference").await;
        if let Some((kind, key)) = scope {
            set_scope(&db, id, kind, key).await;
        }
        apply(&db, "forget", id).await.unwrap();
        sqlx::query(
            "UPDATE conversation_spaces SET sensitivity = 'personal' WHERE id = 'sp_lowered'",
        )
        .execute(&pool)
        .await
        .unwrap();
        apply(&db, "restore", id).await.unwrap();
        assert_eq!(
            audience(&db, id).await,
            shared_with("conversation", None),
            "{id}"
        );
    }

    // The space it was shared with is gone.
    insert_space(&pool, "sp_gone", "Gone", "personal").await;
    insert_chat_memory(&pool, "orphan", "chat", "preference").await;
    set_scope(&db, "orphan", "space", Some("sp_gone")).await;
    apply(&db, "forget", "orphan").await.unwrap();
    sqlx::query("DELETE FROM conversation_spaces WHERE id = 'sp_gone'")
        .execute(&pool)
        .await
        .unwrap();
    apply(&db, "restore", "orphan").await.unwrap();
    assert_eq!(
        audience(&db, "orphan").await,
        shared_with("conversation", None)
    );

    // Forgotten before the scope was recorded.
    let unknown = create(&db, "Old fact", "personal", None).await;
    apply(&db, "forget", &unknown).await.unwrap();
    sqlx::query(
        "UPDATE conversation_memory_attributes SET forgotten_scope_kind = NULL WHERE item_id = ?",
    )
    .bind(&unknown)
    .execute(&pool)
    .await
    .unwrap();
    apply(&db, "restore", &unknown).await.unwrap();
    assert_eq!(
        audience(&db, &unknown).await,
        shared_with("conversation", None)
    );

    // Not forgotten, so there is nothing to restore.
    assert!(matches!(
        apply(&db, "restore", &unknown).await,
        Err(AppError::NotFound(_))
    ));
}

#[tokio::test]
async fn restoring_one_memory_keeps_the_text_of_another_forgotten_one_suppressed() {
    let (db, pool) = setup().await;
    let first = create(&db, "Allergic to nuts", "personal", None).await;
    let second = create(&db, "Avoids nuts", "personal", None).await;
    // Both rest on the same words of the same message.
    sqlx::query("DELETE FROM conversation_memory_evidence WHERE item_id = ?")
        .bind(&second)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_evidence \
            (item_id, ordinal, message_id, sequence, role, start_byte, end_byte, \
             content_digest, purpose) \
         SELECT ?, ordinal, message_id, sequence, role, start_byte, end_byte, \
                content_digest, purpose \
         FROM conversation_memory_evidence WHERE item_id = ?",
    )
    .bind(&second)
    .bind(&first)
    .execute(&pool)
    .await
    .unwrap();
    let suppressed = || async {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM conversation_memory_suppressions")
            .fetch_one(&pool)
            .await
            .unwrap()
    };

    apply(&db, "forget", &first).await.unwrap();
    apply(&db, "forget", &second).await.unwrap();
    apply(&db, "restore", &first).await.unwrap();
    assert_eq!(suppressed().await, 1, "the second one must stay forgotten");
    apply(&db, "restore", &second).await.unwrap();
    assert_eq!(suppressed().await, 0);
}

#[tokio::test]
async fn a_memory_that_came_from_no_chat_cannot_be_kept_to_one() {
    let (db, pool) = setup().await;
    insert_chat(&pool, "chat", "space_general").await;
    insert_chat_memory(&pool, "learned", "chat", "preference").await;
    let typed = create(&db, "Prefers tea", "personal", None).await;

    let mut request = command("scope", &typed);
    request.scope = Some("conversation".into());
    let refused = commands::memory_apply_command_impl(&db, &NoopHubSpokeTrigger, request).await;
    assert!(matches!(refused, Err(AppError::PermissionDenied(_))));

    let result = commands::memory_bulk_command_impl(
        &db,
        &NoopHubSpokeTrigger,
        MemoryBulkCommandRequestDto {
            action: "scope".into(),
            memory_ids: vec![typed.clone(), "learned".into(), " ".into()],
            scope: Some("conversation".into()),
            space_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(result.updated_count, 1);
    assert_eq!(result.skipped_ids, vec![typed.clone()]);
    assert_eq!(audience(&db, &typed).await, shared_with("personal", None));
}

#[tokio::test]
async fn a_memory_a_hub_accepted_from_here_is_not_labelled_as_pulled() {
    let (db, pool) = setup().await;
    let pulled = create(&db, "From the Hub", "personal", None).await;
    let forwarded = create(&db, "Sent to the Hub", "personal", None).await;
    mark_pulled(&pool, &pulled, false).await;
    mark_pulled(&pool, &forwarded, false).await;
    sqlx::query(
        "UPDATE hub_pulled_memories SET origin = 'spoke_forwarded' WHERE local_memory_id = ?",
    )
    .bind(&forwarded)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(item(&db, &pulled).await.origin, "hub_pulled");
    assert_eq!(item(&db, &forwarded).await.origin, "manual");
}

#[tokio::test]
async fn a_memory_the_hub_withdrew_stays_forgotten() {
    let (db, pool) = setup().await;
    let withdrawn = create(&db, "Withdrawn on the Hub", "personal", None).await;
    let kept = create(&db, "Still on the Hub", "personal", None).await;
    mark_pulled(&pool, &withdrawn, true).await;
    mark_pulled(&pool, &kept, false).await;

    let hub = RecordingHub::default();
    bulk(&db, &hub, "forget", &[&withdrawn, &kept]).await;
    hub.take();

    assert!(matches!(
        apply(&db, "restore", &withdrawn).await,
        Err(AppError::PermissionDenied(_))
    ));
    let result = bulk(&db, &hub, "restore", &[&withdrawn, &kept]).await;
    assert_eq!(result.updated_count, 1);
    assert_eq!(result.skipped_ids, vec![withdrawn.clone()]);
    assert!(item(&db, &withdrawn).await.forgotten);
    assert!(!item(&db, &kept).await.forgotten);
    assert!(hub.take().is_empty(), "a restore stays on this device");
}

#[tokio::test]
async fn bulk_actions_count_each_memory_once_and_tell_the_hub() {
    let (db, _pool) = setup().await;
    let hub = RecordingHub::default();
    let first = create(&db, "First", "personal", None).await;
    let second = create(&db, "Second", "personal", None).await;

    let verified = bulk(&db, &hub, "verify", &[&first, &first, &second]).await;
    assert_eq!(verified.updated_count, 2);
    assert!(verified.skipped_ids.is_empty());
    assert_eq!(
        hub.take(),
        vec![
            format!("Verify {first} - -"),
            format!("Verify {second} - -")
        ]
    );

    let forgotten = bulk(&db, &hub, "forget", &[&first, "missing"]).await;
    assert_eq!(forgotten.updated_count, 1);
    assert_eq!(forgotten.skipped_ids, vec!["missing".to_owned()]);
    assert_eq!(hub.take(), vec![format!("Forget {first} - -")]);

    // A failed change tells the Hub nothing.
    assert!(
        commands::memory_apply_command_impl(&db, &hub, command("verify", &first))
            .await
            .is_err()
    );
    assert!(hub.take().is_empty());
}

#[tokio::test]
async fn catalog_lists_and_counts_inherited_scopes_as_chats_read_them() {
    let (db, pool) = setup().await;
    insert_space(&pool, "sp_work", "Work", "restricted").await;
    sqlx::query(
        "INSERT INTO learning_programs \
            (id, title, goal, status, revision, prior_knowledge, minutes_per_session, model_name, created_at) \
         VALUES ('prog', 'Course', 'Learn', 'active', 0, '', 20, 'm', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO git_reviews (id, root, title, comparison_json, created_at, updated_at) \
         VALUES ('rev', NULL, 'Review', '{}', 0, 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    for (chat, update) in [
        ("plain", None),
        ("folder", Some("explorer_root = '/code'")),
        ("course", Some("program_id = 'prog'")),
        ("review", Some("review_id = 'rev'")),
        (
            "folder_review",
            Some("explorer_root = '/code', review_id = 'rev'"),
        ),
    ] {
        insert_chat(&pool, chat, "sp_work").await;
        if let Some(update) = update {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "UPDATE conversations SET {update} WHERE id = '{chat}'"
            )))
            .execute(&pool)
            .await
            .unwrap();
        }
        insert_chat_memory(&pool, &format!("{chat}_fact"), chat, "user_fact").await;
        insert_chat_memory(&pool, &format!("{chat}_decision"), chat, "decision").await;
    }

    for (id, scope, space_id) in [
        ("plain_fact", "space", Some("sp_work")),
        ("plain_decision", "conversation", None),
        ("folder_fact", "folder", None),
        ("course_fact", "course", None),
        ("review_fact", "conversation", None),
        ("folder_review_fact", "folder", None),
        ("folder_decision", "conversation", None),
    ] {
        assert_eq!(
            audience(&db, id).await,
            shared_with(scope, space_id),
            "{id}"
        );
    }
    // The space name goes only with a memory the space can read, but the chat's
    // sensitivity is still shown.
    let private = item(&db, "plain_decision").await;
    assert_eq!(private.space_name, None);
    assert_eq!(private.space_sensitivity, "restricted");

    let by_scope = |scope: &str| MemoryCatalogRequestDto {
        scope: Some(scope.into()),
        ..Default::default()
    };
    assert_eq!(list_ids(&db, by_scope("space")).await, ids(&["plain_fact"]));
    assert_eq!(
        list_ids(&db, by_scope("course")).await,
        ids(&["course_fact"])
    );
    assert_eq!(
        list_ids(&db, by_scope("folder")).await,
        ids(&["folder_fact", "folder_review_fact"])
    );
    assert_eq!(
        list_ids(
            &db,
            MemoryCatalogRequestDto {
                space_id: Some("sp_work".into()),
                ..Default::default()
            }
        )
        .await,
        ids(&["plain_fact"])
    );

    // The sidebar counts the same memories the list shows.
    let counts = commands::memory_get_summary_counts_impl(&db).await.unwrap();
    assert_eq!(counts.active, 10);
    let work = counts
        .by_space
        .iter()
        .find(|space| space.space_id == "sp_work")
        .unwrap();
    assert_eq!(work.active_count, 1);
}

#[tokio::test]
async fn an_expired_memory_is_archived_and_no_longer_counted() {
    let (db, _pool) = setup().await;
    let expired = commands::memory_create_impl(
        &db,
        &NoopHubSpokeTrigger,
        MemoryCreateRequestDto {
            text: "On call this week".into(),
            kind: "user_fact".into(),
            scope: "personal".into(),
            space_id: None,
            valid_from: Some("2020-01-01T00:00:00Z".into()),
            valid_until: Some("2020-01-08T00:00:00Z".into()),
        },
    )
    .await
    .unwrap()
    .item_id;
    let current = create(&db, "Works remotely", "personal", None).await;

    let lifecycle = |lifecycle: &str| MemoryCatalogRequestDto {
        lifecycle: Some(lifecycle.into()),
        ..Default::default()
    };
    assert_eq!(list_ids(&db, lifecycle("active")).await, ids(&[&current]));
    assert_eq!(list_ids(&db, lifecycle("archived")).await, ids(&[&expired]));
    let counts = commands::memory_get_summary_counts_impl(&db).await.unwrap();
    assert_eq!((counts.active, counts.personal, counts.archived), (1, 1, 1));
}

#[tokio::test]
async fn unusable_input_is_refused() {
    let (db, _pool) = setup().await;
    let request = |text: &str, scope: &str, space_id: Option<&str>, until: Option<&str>| {
        MemoryCreateRequestDto {
            text: text.into(),
            kind: "user_fact".into(),
            scope: scope.into(),
            space_id: space_id.map(str::to_owned),
            valid_from: None,
            valid_until: until.map(str::to_owned),
        }
    };
    for (case, bad) in [
        ("blank text", request("  ", "personal", None, None)),
        ("no space chosen", request("Fact", "space", None, None)),
        (
            "unknown space",
            request("Fact", "space", Some("nope"), None),
        ),
        (
            "private without a chat",
            request("Fact", "conversation", None, None),
        ),
        (
            "not a timestamp",
            request("Fact", "personal", None, Some("2026-12-31")),
        ),
    ] {
        let result = commands::memory_create_impl(&db, &NoopHubSpokeTrigger, bad).await;
        assert!(matches!(result, Err(AppError::InvalidInput(_))), "{case}");
    }
}
