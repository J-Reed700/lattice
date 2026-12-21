//! A write that reads first decides on what it reads once the write lock is
//! its own, and a write of several statements lands whole or not at all.
use super::*;
use crate::features::conversation::message_bookmark_dto::*;
use crate::features::conversation::space_dto::*;
use crate::infrastructure::persistence::database::initialize_database;
use lattice_core::domain::conversation::MessageRole;
use lattice_core::shared::error::AppError;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::testing::sqlite::file_options;
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::SqlitePool;
use std::time::Duration;

const HELD: Duration = Duration::from_millis(300);

/// Opens a migrated database with two connections already open, so a read never waits for a connection to open behind another writer.
async fn open() -> (tempfile::TempDir, SqlitePool, ConversationRepository) {
    let directory = tempfile::tempdir().unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(file_options(directory.path().join("writes.db")))
        .await
        .unwrap();
    let db = Database::new(pool.clone());
    initialize_database(&db).await.unwrap();
    let first = pool.acquire().await.unwrap();
    let second = pool.acquire().await.unwrap();
    drop(first);
    drop(second);
    (directory, pool, ConversationRepository::new(db))
}

/// Another connection takes the write lock now, runs `sql`, and commits after `HELD`.
async fn another_writer(pool: &SqlitePool, sql: &str) -> tokio::task::JoinHandle<()> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(&mut *tx)
        .await
        .unwrap();
    tokio::spawn(async move {
        tokio::time::sleep(HELD).await;
        tx.commit().await.unwrap();
    })
}

async fn run(pool: &SqlitePool, sql: &str) {
    sqlx::query(sqlx::AssertSqlSafe(sql))
        .execute(pool)
        .await
        .unwrap();
}

async fn seed_document(pool: &SqlitePool, id: &str) {
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum) VALUES (?, ?, ?, 1, '2026-09-01T10:00:00Z', ?)",
    )
    .bind(id)
    .bind(format!("/fixtures/{id}.md"))
    .bind(format!("{id}.md"))
    .bind(format!("checksum-{id}"))
    .execute(pool)
    .await
    .unwrap();
}

async fn count(pool: &SqlitePool, sql: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_message_status_is_not_kept_when_the_conversation_timestamp_is_refused() {
    let (_directory, pool, repo) = open().await;
    let conversation = repo.create("Chat", None).await.unwrap();
    let message = repo
        .add_message(
            &conversation.id.to_string(),
            MessageRole::User,
            "hi",
            1,
            None,
        )
        .await
        .unwrap();
    run(
        &pool,
        "CREATE TRIGGER refuse_for_test BEFORE UPDATE OF updated_at ON conversations BEGIN SELECT RAISE(ABORT, 'refused for the test'); END",
    )
    .await;

    let outcome = repo.update_message_status(&message.id, "failed").await;

    assert!(outcome.is_err());
    let status: String =
        sqlx::query_scalar("SELECT status FROM conversation_messages WHERE id = ?")
            .bind(&message.id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(status, "completed");
}

#[tokio::test]
async fn bookmarking_a_message_deleted_meanwhile_finds_it_gone() {
    let (_directory, pool, repo) = open().await;
    let conversation = repo.create("Chat", None).await.unwrap();
    let message = repo
        .add_message(
            &conversation.id.to_string(),
            MessageRole::User,
            "hi",
            1,
            None,
        )
        .await
        .unwrap();
    let other = another_writer(
        &pool,
        &format!(
            "DELETE FROM conversation_messages WHERE id = '{}'",
            message.id
        ),
    )
    .await;

    let outcome = repo
        .bookmark_conversation_message(BookmarkConversationMessageRequestDto {
            conversation_id: conversation.id.to_string(),
            message_id: message.id.clone(),
            title: None,
            note: None,
        })
        .await;

    other.await.unwrap();
    assert!(matches!(outcome, Err(AppError::NotFound(_))), "{outcome:?}");
}

#[tokio::test]
async fn adding_a_conversation_deleted_meanwhile_to_a_journal_finds_it_gone() {
    let (_directory, pool, repo) = open().await;
    let conversation = repo.create("Chat", None).await.unwrap();
    run(
        &pool,
        "INSERT INTO journals (id, name) VALUES ('journal-1', 'Reading')",
    )
    .await;
    let other = another_writer(
        &pool,
        &format!("DELETE FROM conversations WHERE id = '{}'", conversation.id),
    )
    .await;

    let outcome = repo
        .add_conversation_to_journal(AddConversationToJournalRequestDto {
            journal_space_id: "journal-1".into(),
            conversation_id: conversation.id.to_string(),
        })
        .await;

    other.await.unwrap();
    assert!(matches!(outcome, Err(AppError::NotFound(_))), "{outcome:?}");
}

#[tokio::test]
async fn removing_an_owner_while_the_other_owner_is_removed_keeps_one() {
    let (_directory, pool, repo) = open().await;
    run(
        &pool,
        "INSERT INTO conversation_spaces (id, name) VALUES ('space-1', 'Team')",
    )
    .await;
    for member in ["owner-a", "owner-b"] {
        run(
            &pool,
            &format!("INSERT INTO collaborator_profiles (id, display_name) VALUES ('{member}', '{member}')"),
        )
        .await;
        run(
            &pool,
            &format!("INSERT INTO conversation_space_members (space_id, member_id, role) VALUES ('space-1', '{member}', 'owner')"),
        )
        .await;
    }
    let other = another_writer(
        &pool,
        "DELETE FROM conversation_space_members WHERE space_id = 'space-1' AND member_id = 'owner-b'",
    )
    .await;

    let outcome = repo
        .remove_conversation_space_member(RemoveConversationSpaceMemberRequestDto {
            space_id: "space-1".into(),
            member_id: "owner-a".into(),
        })
        .await;

    other.await.unwrap();
    assert!(
        matches!(outcome, Err(AppError::InvalidInput(_))),
        "{outcome:?}"
    );
    assert_eq!(
        count(
            &pool,
            "SELECT COUNT(*) FROM conversation_space_members WHERE space_id = 'space-1'"
        )
        .await,
        1
    );
}

#[tokio::test]
async fn assigning_a_document_deleted_meanwhile_to_a_space_finds_it_gone() {
    let (_directory, pool, repo) = open().await;
    run(
        &pool,
        "INSERT INTO conversation_spaces (id, name) VALUES ('space-1', 'Team')",
    )
    .await;
    seed_document(&pool, "doc-1").await;
    let other = another_writer(&pool, "DELETE FROM documents WHERE id = 'doc-1'").await;

    let outcome = repo
        .set_document_space_membership("doc-1".into(), "space-1".into(), true)
        .await;

    other.await.unwrap();
    assert!(matches!(outcome, Err(AppError::NotFound(_))), "{outcome:?}");
}

#[tokio::test]
async fn assigning_documents_to_a_space_lands_whole_or_not_at_all() {
    let (_directory, pool, repo) = open().await;
    run(
        &pool,
        "INSERT INTO conversation_spaces (id, name) VALUES ('space-1', 'Team')",
    )
    .await;
    let ids: Vec<String> = (0..=250).map(|n| format!("doc-{n:03}")).collect();
    for id in &ids {
        seed_document(&pool, id).await;
    }
    run(
        &pool,
        "CREATE TRIGGER refuse_for_test BEFORE INSERT ON document_space_memberships WHEN NEW.document_id = 'doc-250' BEGIN SELECT RAISE(ABORT, 'refused for the test'); END",
    )
    .await;

    let outcome = repo
        .set_documents_space_membership(ids, "space-1".into(), true)
        .await;

    assert!(outcome.is_err());
    assert_eq!(
        count(&pool, "SELECT COUNT(*) FROM document_space_memberships").await,
        0,
        "the first batch of 250 must not stay when the second is refused"
    );
}

#[tokio::test]
async fn assigning_documents_one_of_which_is_deleted_meanwhile_finds_it_gone() {
    let (_directory, pool, repo) = open().await;
    run(
        &pool,
        "INSERT INTO conversation_spaces (id, name) VALUES ('space-1', 'Team')",
    )
    .await;
    seed_document(&pool, "doc-a").await;
    seed_document(&pool, "doc-b").await;
    let other = another_writer(&pool, "DELETE FROM documents WHERE id = 'doc-b'").await;

    let outcome = repo
        .set_documents_space_membership(
            vec!["doc-a".into(), "doc-b".into()],
            "space-1".into(),
            true,
        )
        .await;

    other.await.unwrap();
    assert!(matches!(outcome, Err(AppError::NotFound(_))), "{outcome:?}");
}

#[tokio::test]
async fn a_title_is_not_kept_when_the_system_prompt_change_is_refused() {
    let (_directory, pool, repo) = open().await;
    let conversation = repo.create("Chat", None).await.unwrap();
    run(
        &pool,
        "CREATE TRIGGER refuse_for_test BEFORE UPDATE OF system_prompt ON conversations BEGIN SELECT RAISE(ABORT, 'refused for the test'); END",
    )
    .await;

    let outcome = repo
        .update(
            &conversation.id.to_string(),
            Some("Renamed"),
            Some(Some("Be brief")),
            None,
            None,
        )
        .await;

    assert!(outcome.is_err());
    let title: String = sqlx::query_scalar("SELECT title FROM conversations WHERE id = ?")
        .bind(conversation.id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(title, "Chat");
}

fn journal_not_found<T>(outcome: &Result<T, AppError>) -> bool {
    matches!(outcome, Err(AppError::NotFound(message)) if message.starts_with("Journal not found"))
}

#[tokio::test]
async fn removing_a_conversation_from_a_journal_deleted_meanwhile_finds_the_journal_gone() {
    let (_directory, pool, repo) = open().await;
    let conversation = repo.create("Chat", None).await.unwrap();
    run(
        &pool,
        "INSERT INTO journals (id, name) VALUES ('journal-1', 'Reading')",
    )
    .await;
    let other = another_writer(&pool, "DELETE FROM journals WHERE id = 'journal-1'").await;

    let outcome = repo
        .remove_conversation_from_journal(RemoveConversationFromJournalRequestDto {
            journal_space_id: "journal-1".into(),
            conversation_id: conversation.id.to_string(),
        })
        .await;

    other.await.unwrap();
    assert!(journal_not_found(&outcome), "{outcome:?}");
}

#[tokio::test]
async fn pinning_a_journal_entry_in_a_journal_deleted_meanwhile_finds_the_journal_gone() {
    let (_directory, pool, repo) = open().await;
    let conversation = repo.create("Chat", None).await.unwrap();
    run(
        &pool,
        "INSERT INTO journals (id, name) VALUES ('journal-1', 'Reading')",
    )
    .await;
    let other = another_writer(&pool, "DELETE FROM journals WHERE id = 'journal-1'").await;

    let outcome = repo
        .set_journal_entry_pinned(SetJournalEntryPinnedRequestDto {
            journal_space_id: "journal-1".into(),
            conversation_id: conversation.id.to_string(),
            pinned: true,
        })
        .await;

    other.await.unwrap();
    assert!(journal_not_found(&outcome), "{outcome:?}");
}

#[tokio::test]
async fn adding_a_member_to_a_space_deleted_meanwhile_finds_it_gone() {
    let (_directory, pool, repo) = open().await;
    run(
        &pool,
        "INSERT INTO conversation_spaces (id, name) VALUES ('space-1', 'Team')",
    )
    .await;
    let other = another_writer(
        &pool,
        "DELETE FROM conversation_spaces WHERE id = 'space-1'",
    )
    .await;

    let outcome = repo
        .upsert_conversation_space_member(UpsertConversationSpaceMemberRequestDto {
            space_id: "space-1".into(),
            member_id: "member-1".into(),
            display_name: None,
            email: None,
            avatar_url: None,
            role: "editor".into(),
        })
        .await;

    other.await.unwrap();
    assert!(matches!(outcome, Err(AppError::NotFound(_))), "{outcome:?}");
}

#[tokio::test]
async fn moving_a_conversation_to_a_space_deleted_meanwhile_finds_it_gone() {
    let (_directory, pool, repo) = open().await;
    let conversation = repo.create("Chat", None).await.unwrap();
    run(
        &pool,
        "INSERT INTO conversation_spaces (id, name) VALUES ('space-1', 'Team')",
    )
    .await;
    let other = another_writer(
        &pool,
        "DELETE FROM conversation_spaces WHERE id = 'space-1'",
    )
    .await;

    let outcome = repo
        .move_conversation_to_space(MoveConversationToSpaceRequestDto {
            conversation_id: conversation.id.to_string(),
            space_id: "space-1".into(),
        })
        .await;

    other.await.unwrap();
    assert!(matches!(outcome, Err(AppError::NotFound(_))), "{outcome:?}");
}

#[tokio::test]
async fn internal_library_snapshots_conversation_is_hidden_and_immutable() {
    let (_directory, pool, repo) = open().await;
    let sentinel = super::conversations::INTERNAL_LIBRARY_SNAPSHOTS_ID;
    run(
        &pool,
        &format!(
            "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
             VALUES ('{sentinel}', 'Saved Web Snapshots', 'space_general', '2026-10-13T00:00:00Z', '2026-10-13T00:00:00Z')"
        ),
    )
    .await;
    let real = repo.create("Visible Chat", None).await.unwrap();

    let listed = repo.find_all(None, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, real.id);
    assert_eq!(repo.count().await.unwrap(), 1);
    assert!(repo.find_by_id(sentinel).await.unwrap().is_none());
    assert!(repo.find_aggregate_by_id(sentinel).await.unwrap().is_none());
    assert!(!repo.exists(sentinel).await.unwrap());

    let explorer = repo
        .list_conversations_explorer(ListConversationsExplorerQueryDto {
            space_id: None,
            program_id: None,
            query: None,
            saved_only: None,
            bookmarked_only: None,
            pinned_only: None,
            has_message_bookmarks: None,
            include_archived: Some(true),
            limit: Some(50),
            offset: Some(0),
        })
        .await
        .unwrap();
    assert_eq!(explorer.conversations.len(), 1);
    assert_eq!(explorer.conversations[0].id, real.id.to_string());

    assert!(matches!(
        repo.delete(sentinel).await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.update_title(sentinel, "Hacked").await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.update(sentinel, Some("Hacked"), None, None, None)
            .await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.set_conversation_archived(SetConversationStateRequestDto {
            conversation_id: sentinel.into(),
            value: true,
        })
        .await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.move_conversation_to_space(MoveConversationToSpaceRequestDto {
            conversation_id: sentinel.into(),
            space_id: "space_general".into(),
        })
        .await,
        Err(AppError::NotFound(_))
    ));

    let still_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversations WHERE id = ?)")
            .bind(sentinel)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(still_exists);
}

#[tokio::test]
async fn hub_inbox_conversation_is_hidden_and_undeletable() {
    let (_directory, pool, repo) = open().await;
    let inbox = "hub_inbox:space_general";
    run(
        &pool,
        &format!(
            "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
             VALUES ('{inbox}', 'Memory Hub Inbox (space_general)', 'space_general', '2026-10-13T00:00:00Z', '2026-10-13T00:00:00Z')"
        ),
    )
    .await;
    run(
        &pool,
        &format!(
            "INSERT INTO conversation_memory_items (id, conversation_id, kind, label, created_at_sequence, changed_at_sequence, created_at, updated_at) \
             VALUES ('mem-inbox-1', '{inbox}', 'user_fact', 'Owner prefers concise answers', 1, 1, '2026-10-13T00:00:00Z', '2026-10-13T00:00:00Z')"
        ),
    )
    .await;
    let real = repo.create("Visible Chat", None).await.unwrap();

    let listed = repo.find_all(None, None).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, real.id);
    assert_eq!(repo.count().await.unwrap(), 1);
    assert!(repo.find_by_id(inbox).await.unwrap().is_none());
    assert!(repo.find_aggregate_by_id(inbox).await.unwrap().is_none());
    assert!(!repo.exists(inbox).await.unwrap());

    let explorer = repo
        .list_conversations_explorer(ListConversationsExplorerQueryDto {
            space_id: None,
            program_id: None,
            query: None,
            saved_only: None,
            bookmarked_only: None,
            pinned_only: None,
            has_message_bookmarks: None,
            include_archived: Some(true),
            limit: Some(50),
            offset: Some(0),
        })
        .await
        .unwrap();
    assert_eq!(explorer.conversations.len(), 1);
    assert_eq!(explorer.conversations[0].id, real.id.to_string());

    assert!(matches!(
        repo.delete(inbox).await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.update_title(inbox, "Renamed").await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repo.move_conversation_to_space(MoveConversationToSpaceRequestDto {
            conversation_id: inbox.into(),
            space_id: "space_general".into(),
        })
        .await,
        Err(AppError::NotFound(_))
    ));

    let still_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversations WHERE id = ?)")
            .bind(inbox)
            .fetch_one(&pool)
            .await
            .unwrap();
    let memory_exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM conversation_memory_items WHERE id = ?)")
            .bind("mem-inbox-1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(still_exists);
    assert!(memory_exists);
}
