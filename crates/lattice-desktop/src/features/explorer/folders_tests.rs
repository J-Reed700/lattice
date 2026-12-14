//! Each folder change lands as one unit of work, and what it checks is
//! checked once the write lock is the writer's own.
use super::{folders, repository};
use crate::features::conversation::repository::ConversationRepository;
use lattice_core::shared::persistence::Database;
use sqlx::sqlite::SqlitePoolOptions;
use sqlx::SqlitePool;
use std::time::Duration;

const ROOT: &str = "/w/a";

async fn database() -> (SqlitePool, Database, tempfile::TempDir) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("explorer.db");
    lattice_core::shared::testing::sqlite::write_migrated(&path)
        .await
        .unwrap();
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect_with(lattice_core::shared::testing::sqlite::file_options(&path))
        .await
        .unwrap();
    let db = Database::new(pool.clone());
    sqlx::query("INSERT INTO conversation_spaces (id, name) VALUES ('space_music', 'Music')")
        .execute(&pool)
        .await
        .unwrap();
    repository::record_folder_opened(&db, ROOT, "a", "2026-10-01T10:00:00.000Z")
        .await
        .unwrap();
    (pool, db, directory)
}

async fn thread(db: &Database) -> String {
    ConversationRepository::new(db.clone())
        .create_conversation("Voices", None)
        .await
        .unwrap()
        .id
        .to_string()
}

async fn root_of(pool: &SqlitePool, id: &str) -> Option<String> {
    sqlx::query_scalar("SELECT explorer_root FROM conversations WHERE id = ?")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Runs `change` in another writer that commits after the call under test
/// has started waiting for the write lock.
async fn after_another_writer<F, Fut, T>(pool: &SqlitePool, statement: &str, call: F) -> T
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = T>,
{
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await.unwrap();
    sqlx::query(sqlx::AssertSqlSafe(statement))
        .execute(&mut *tx)
        .await
        .unwrap();
    let other = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        tx.commit().await.unwrap();
    });
    let result = call().await;
    other.await.unwrap();
    result
}

#[tokio::test]
async fn a_thread_that_cannot_be_filed_in_its_folders_space_is_not_bound() {
    let (pool, db, _directory) = database().await;
    folders::set_settings(&db, ROOT, "", "space_music")
        .await
        .unwrap();
    let id = thread(&db).await;
    sqlx::query(
        "CREATE TRIGGER refuse_move BEFORE UPDATE OF space_id ON conversations \
         BEGIN SELECT RAISE(ABORT, 'injected'); END",
    )
    .execute(&pool)
    .await
    .unwrap();

    let result = folders::bind_thread(&db, &id, Some(ROOT)).await;

    assert!(result.is_err());
    assert_eq!(root_of(&pool, &id).await, None);
}

#[tokio::test]
async fn a_space_archived_meanwhile_is_not_given_to_a_folder() {
    let (pool, db, _directory) = database().await;

    let result = after_another_writer(
        &pool,
        "UPDATE conversation_spaces SET is_archived = 1 WHERE id = 'space_music'",
        || folders::set_settings(&db, ROOT, "", "space_music"),
    )
    .await;

    assert!(result.is_err());
    let space: Option<String> =
        sqlx::query_scalar("SELECT space_id FROM explorer_folders WHERE root = ?")
            .bind(ROOT)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(space, None);
}

#[tokio::test]
async fn a_thread_unbound_meanwhile_is_not_remembered_as_the_folders() {
    let (pool, db, _directory) = database().await;
    let id = thread(&db).await;
    repository::set_conversation_root(&db, &id, Some(ROOT))
        .await
        .unwrap();
    let unbind = format!("UPDATE conversations SET explorer_root = NULL WHERE id = '{id}'");

    let result =
        after_another_writer(&pool, &unbind, || folders::remember_thread(&db, ROOT, &id)).await;

    assert!(result.is_err());
    let last: Option<String> =
        sqlx::query_scalar("SELECT last_thread_id FROM explorer_folders WHERE root = ?")
            .bind(ROOT)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(last, None);
}

#[tokio::test]
async fn only_a_folder_in_the_list_is_known() {
    let (_pool, db, _directory) = database().await;

    assert!(folders::is_known(&db, ROOT).await.unwrap());
    assert!(!folders::is_known(&db, "/w/elsewhere").await.unwrap());
    // A folder inside a listed one is not itself listed.
    assert!(!folders::is_known(&db, "/w/a/src").await.unwrap());
}

#[tokio::test]
async fn explorer_read_file_bytes_rejects_unopened_folder_and_allows_opened_folder() {
    use super::plugin::read_known_folder_file_bytes;
    use lattice_core::shared::fs::scope::Scope;
    use lattice_core::shared::ErrorCode;

    let (_pool, db, _directory) = database().await;
    let folder = tempfile::tempdir().unwrap();
    let payload = b"\x89PNG\r\n\x1a\nhello-preview";
    std::fs::write(folder.path().join("diagram.png"), payload).unwrap();
    let root = folder.path().to_str().unwrap().to_owned();

    // Unopened folder must be refused even when the file exists inside it.
    let err = read_known_folder_file_bytes(&db, root.clone(), "diagram.png".to_owned())
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::PermissionDenied);

    // Once opened in Explorer, reading bytes inside that folder succeeds.
    let scope = Scope::open(&root).unwrap();
    folders::record_open(&db, &scope.root_string())
        .await
        .unwrap();
    let bytes = read_known_folder_file_bytes(&db, root, "diagram.png".to_owned())
        .await
        .unwrap();
    assert_eq!(bytes, payload);
}
