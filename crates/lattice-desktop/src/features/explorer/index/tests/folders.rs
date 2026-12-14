//! The folders list: its table against the real migrations, adoption of
//! index directories from before it, what each row says about its index,
//! and removal with and without the folder's threads.

use super::*;
use crate::features::conversation::repository::ConversationRepository;
use crate::features::explorer::{folders, repository};
use lattice_core::domain::conversation::MessageRole;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::AppError;

async fn database() -> Database {
    let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    Database::new(pool)
}

/// A conversation with one message, bound to `root` when given.
async fn thread(db: &Database, root: Option<&Path>, title: &str) -> String {
    let conversations = ConversationRepository::new(db.clone());
    let conversation = conversations
        .create_conversation(title, None)
        .await
        .unwrap();
    let id = conversation.id.to_string();
    conversations
        .add_message(&id, MessageRole::User, "Where does it start?", 4, None)
        .await
        .unwrap();
    if let Some(root) = root {
        repository::set_conversation_root(db, &id, Some(&text(root)))
            .await
            .unwrap();
    }
    id
}

#[tokio::test]
async fn the_table_lists_pinned_first_then_the_most_recently_opened() {
    let db = database().await;
    repository::record_folder_opened(&db, "/w/a", "a", "2026-10-01T10:00:00.000Z")
        .await
        .unwrap();
    repository::record_folder_opened(&db, "/w/b", "b", "2026-10-01T11:00:00.000Z")
        .await
        .unwrap();
    repository::record_folder_opened(&db, "/w/c", "c", "2026-10-01T12:00:00.000Z")
        .await
        .unwrap();
    // Opened again: it moves up and keeps its name and when it was added.
    repository::record_folder_opened(&db, "/w/a", "other", "2026-10-02T09:00:00.000Z")
        .await
        .unwrap();
    repository::set_folder_pinned(&db, "/w/b", true)
        .await
        .unwrap();

    let rows = repository::list_folders(&db).await.unwrap();
    let order: Vec<&str> = rows.iter().map(|row| row.root.as_str()).collect();
    assert_eq!(order, vec!["/w/b", "/w/a", "/w/c"]);
    let a = &rows[1];
    assert_eq!(
        (
            a.name.as_str(),
            a.added_at.as_str(),
            a.last_opened_at.as_str()
        ),
        ("a", "2026-10-01T10:00:00.000Z", "2026-10-02T09:00:00.000Z")
    );
    assert!(rows[0].pinned && !a.pinned);

    // Adopting never overrides a row; renaming does.
    repository::adopt_folder(&db, "/w/a", "adopted", "2020-01-01T00:00:00.000Z")
        .await
        .unwrap();
    repository::rename_folder(&db, "/w/c", "Client work")
        .await
        .unwrap();
    let names: Vec<String> = repository::list_folders(&db)
        .await
        .unwrap()
        .into_iter()
        .map(|row| row.name)
        .collect();
    assert_eq!(names, vec!["b", "a", "Client work"]);
    assert!(matches!(
        repository::rename_folder(&db, "/w/missing", "x").await,
        Err(AppError::NotFound(_))
    ));
    assert!(matches!(
        repository::set_folder_pinned(&db, "/w/missing", true).await,
        Err(AppError::NotFound(_))
    ));

    // An empty name goes back to the folder's own.
    folders::rename(&db, "/w/c", "   ").await.unwrap();
    assert_eq!(repository::list_folders(&db).await.unwrap()[2].name, "c");

    // Threads are counted per folder; ordinary chats are not.
    thread(&db, Some(Path::new("/w/a")), "one").await;
    thread(&db, Some(Path::new("/w/a")), "two").await;
    thread(&db, None, "chat").await;
    let counts = repository::thread_counts(&db).await.unwrap();
    assert_eq!(counts.len(), 1);
    assert_eq!(counts.get("/w/a"), Some(&2));
    assert_eq!(
        repository::folder_threads(&db, "/w/a").await.unwrap().len(),
        2
    );

    repository::delete_folder(&db, "/w/c").await.unwrap();
    assert_eq!(repository::list_folders(&db).await.unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_list_adopts_indexes_without_a_row_and_says_what_each_holds() {
    let rig = Rig::new();
    let db = database().await;
    let embedder = FakeEmbedder::new("model-a");
    let manager = rig.manager(&embedder).await;

    // Indexed before the list existed: a directory and no row.
    let old = rig.project(
        "old",
        &[
            ("main.rs", "fn main() {}\n"),
            ("lib.rs", "pub fn lib() {}\n"),
        ],
    );
    open_settled(&manager, &old).await;
    // A folder, and one inside it that reuses its index.
    let parent = rig.project(
        "repo",
        &[
            ("README.md", "# Repo\n"),
            ("app/src/main.rs", "fn main() {}\n"),
        ],
    );
    let child = parent.join("app");
    for root in [&parent, &child] {
        open_settled(&manager, root).await;
        folders::record_open(&db, &text(root)).await.unwrap();
    }
    // One whose folder has since gone from disk.
    let gone = rig.project("gone", &[("a.rs", "fn a() {}\n")]);
    open_settled(&manager, &gone).await;
    folders::record_open(&db, &text(&gone)).await.unwrap();
    manager.close().await;
    std::fs::remove_dir_all(&gone).unwrap();
    // The home folder: picked, never indexed.
    folders::record_open(&db, &text(&rig.home)).await.unwrap();
    thread(&db, Some(child.as_path()), "about the app").await;

    let listed = folders::list(&db, &manager).await.unwrap();
    assert_eq!(listed.home, Some(text(&rig.home)));
    assert_eq!(listed.folders.len(), 5);
    let find = |root: &Path| {
        listed
            .folders
            .iter()
            .find(|folder| folder.root == text(root))
            .unwrap()
    };

    let adopted = find(&old);
    assert_eq!(adopted.name, "old");
    assert!(adopted.exists);
    assert_eq!(adopted.index.state, FolderIndexSummaryState::Indexed);
    assert_eq!(
        (
            adopted.index.files_total,
            adopted.index.passages_embedded,
            adopted.index.passages_total
        ),
        (2, 2, 2)
    );
    assert!(adopted.index.bytes > 0);
    assert_eq!(adopted.index.index_root, None);

    let reused = find(&child);
    assert_eq!(reused.index.state, FolderIndexSummaryState::Indexed);
    assert_eq!(reused.index.index_root, Some(text(&parent)));
    assert_eq!(reused.index.bytes, 0, "no index of its own");
    assert_eq!(reused.index.files_total, 1, "counts cover the sub-folder");
    assert_eq!(reused.thread_count, 1);
    assert_eq!(find(&parent).thread_count, 0);

    assert_eq!(
        find(&rig.home).index.state,
        FolderIndexSummaryState::Refused
    );
    assert!(!find(&gone).exists);

    // Listing again adopts nothing twice.
    assert_eq!(folders::list(&db, &manager).await.unwrap().folders.len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_building_folder_lists_live_open_or_not_and_a_stopped_build_as_paused() {
    let rig = Rig::new();
    let db = database().await;
    let embedder = FakeEmbedder::new("model-a");
    embedder.delay_ms.store(40, Ordering::SeqCst);
    let manager = rig.manager(&embedder).await;
    let files: Vec<(String, String)> = (0..40)
        .map(|n| {
            (
                format!("src/m{n:02}.rs"),
                format!("pub fn item_{n}() {{}}\n"),
            )
        })
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let root = rig.project("slow", &refs);
    manager.open(&text(&root)).await.unwrap();
    folders::record_open(&db, &text(&root)).await.unwrap();
    for _ in 0..500 {
        if embedder.batches.load(Ordering::SeqCst) >= 3 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    let live = folders::list(&db, &manager).await.unwrap().folders;
    assert_eq!(live[0].index.state, FolderIndexSummaryState::Indexing);
    assert_eq!(live[0].index.passages_total, 40);

    // Closed, its build runs on and is still listed live.
    manager.close().await;
    for _ in 0..500 {
        let listed = folders::list(&db, &manager).await.unwrap().folders;
        if listed[0].index.state == FolderIndexSummaryState::Indexing {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        folders::list(&db, &manager).await.unwrap().folders[0]
            .index
            .state,
        FolderIndexSummaryState::Indexing
    );

    // The app stops; what is on disk is a paused index.
    manager.jobs.close();
    manager.jobs.drain().await;
    let paused = folders::list(&db, &manager)
        .await
        .unwrap()
        .folders
        .remove(0)
        .index;
    assert_eq!(paused.state, FolderIndexSummaryState::Partial);
    assert!(
        paused.passages_embedded > 0 && paused.passages_embedded < paused.passages_total,
        "{paused:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_folder_keeps_its_threads_unless_asked() {
    let container = crate::tests::common::setup_test_container().await.unwrap();
    let db = container.database().clone();
    let rig = Rig::new();
    let embedder = FakeEmbedder::new("model-a");
    let manager = rig.manager(&embedder).await;
    let root = rig.project("music", &[("synth.rs", "pub fn voice() {}\n")]);
    open_settled(&manager, &root).await;
    folders::record_open(&db, &text(&root)).await.unwrap();
    let voices = thread(&db, Some(root.as_path()), "voices").await;
    let filters = thread(&db, Some(root.as_path()), "filters").await;
    let chat = thread(&db, None, "ordinary").await;

    // Kept: the index and the row go, closed first; the threads stay bound.
    let deleted = folders::remove(&db, &container, &manager, &text(&root), false)
        .await
        .unwrap();
    assert_eq!(deleted, 0);
    assert!(rig.index_dirs().is_empty());
    assert!(manager.search_for(&root).await.is_none());
    assert!(folders::list(&db, &manager)
        .await
        .unwrap()
        .folders
        .is_empty());
    assert_eq!(
        repository::folder_threads(&db, &text(&root))
            .await
            .unwrap()
            .len(),
        2
    );

    // Added again, they are back.
    folders::record_open(&db, &text(&root)).await.unwrap();
    assert_eq!(
        folders::list(&db, &manager).await.unwrap().folders[0].thread_count,
        2
    );

    // Deleted: through the conversation delete, messages and all.
    let deleted = folders::remove(&db, &container, &manager, &text(&root), true)
        .await
        .unwrap();
    assert_eq!(deleted, 2);
    assert!(repository::folder_threads(&db, &text(&root))
        .await
        .unwrap()
        .is_empty());
    for id in [&voices, &filters] {
        let mut read = db.begin_read().await.unwrap();
        let messages: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM conversation_messages WHERE conversation_id = ?",
        )
        .bind(id)
        .fetch_one(&mut *read)
        .await
        .unwrap();
        read.commit().await.unwrap();
        assert_eq!(messages, 0, "{id}");
    }
    let mut read = db.begin_read().await.unwrap();
    let kept: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM conversations WHERE id = ?")
        .bind(&chat)
        .fetch_one(&mut *read)
        .await
        .unwrap();
    read.commit().await.unwrap();
    assert_eq!(kept, 1, "an ordinary chat is not the folder's");
    assert!(folders::list(&db, &manager)
        .await
        .unwrap()
        .folders
        .is_empty());
}

async fn space_of(db: &Database, conversation_id: &str) -> String {
    let mut read = db.begin_read().await.unwrap();
    let space = sqlx::query_scalar("SELECT space_id FROM conversations WHERE id = ?")
        .bind(conversation_id)
        .fetch_one(&mut *read)
        .await
        .unwrap();
    read.commit().await.unwrap();
    space
}

async fn add_space(db: &Database, id: &str, archived: bool) {
    let mut tx = db.begin_write().await.unwrap();
    sqlx::query("INSERT INTO conversation_spaces (id, name, is_archived) VALUES (?, ?, ?)")
        .bind(id)
        .bind(id)
        .bind(i64::from(archived))
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

/// A folder's space and instructions are its own, its threads follow its
/// space, and General is stored as no space at all.
#[tokio::test]
async fn a_folders_settings_carry_its_threads_into_its_space() {
    let db = database().await;
    add_space(&db, "space_music", false).await;
    let root = "/Users/me/MusicVST";
    folders::record_open(&db, root).await.unwrap();
    let first = thread(&db, None, "First").await;
    folders::bind_thread(&db, &first, Some(root)).await.unwrap();
    assert_eq!(space_of(&db, &first).await, "space_general");

    let moved = folders::set_settings(&db, root, "  JUCE, C++20.  ", "space_music")
        .await
        .unwrap();
    assert_eq!(moved, 1);
    assert_eq!(space_of(&db, &first).await, "space_music");
    let row = repository::list_folders(&db).await.unwrap().remove(0);
    assert_eq!(row.instructions.as_deref(), Some("JUCE, C++20."));
    assert_eq!(row.space_id.as_deref(), Some("space_music"));

    // A thread started while the Chat sidebar had another space selected
    // still lands in the folder's.
    let second = thread(&db, None, "Second").await;
    folders::bind_thread(&db, &second, Some(root))
        .await
        .unwrap();
    assert_eq!(space_of(&db, &second).await, "space_music");

    let moved = folders::set_settings(&db, root, "   ", "space_general")
        .await
        .unwrap();
    assert_eq!(moved, 2);
    let row = repository::list_folders(&db).await.unwrap().remove(0);
    assert_eq!(row.instructions, None);
    assert_eq!(row.space_id, None);
    assert_eq!(space_of(&db, &second).await, "space_general");
}

#[tokio::test]
async fn a_folder_cannot_take_a_missing_or_archived_space() {
    let db = database().await;
    add_space(&db, "space_old", true).await;
    let root = "/Users/me/project";
    folders::record_open(&db, root).await.unwrap();
    for space in ["space_nowhere", "space_old"] {
        assert!(matches!(
            folders::set_settings(&db, root, "", space).await,
            Err(AppError::NotFound(_))
        ));
    }
    let long_instructions = "x".repeat(25_000);
    folders::set_settings(&db, root, &long_instructions, "space_general")
        .await
        .unwrap();
    let row = repository::list_folders(&db).await.unwrap().remove(0);
    assert_eq!(
        row.instructions.as_deref(),
        Some(long_instructions.as_str())
    );
    assert!(matches!(
        folders::set_settings(&db, "/Users/me/unlisted", "", "space_general").await,
        Err(AppError::NotFound(_))
    ));
}

async fn last_thread(db: &Database, root: &str) -> Option<String> {
    repository::list_folders(db)
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.root == root)
        .and_then(|row| row.last_thread_id)
}

/// A folder reopens on the thread it last showed, kept on its row; a thread
/// of another folder is refused, and deleting the thread forgets it.
#[tokio::test]
async fn a_folder_remembers_its_last_thread_until_the_thread_is_deleted() {
    let db = database().await;
    let root = "/Users/me/notes";
    let first = thread(&db, Some(Path::new(root)), "First").await;
    let second = thread(&db, Some(Path::new(root)), "Second").await;
    let elsewhere = thread(&db, Some(Path::new("/Users/me/other")), "Other").await;
    let chat = thread(&db, None, "Chat").await;

    // A thread used before the open was recorded lists the folder.
    folders::remember_thread(&db, root, &first).await.unwrap();
    assert_eq!(
        last_thread(&db, root).await.as_deref(),
        Some(first.as_str())
    );
    assert_eq!(
        repository::list_folders(&db).await.unwrap()[0].name,
        "notes"
    );

    // Opening again keeps it; using another thread replaces it.
    folders::record_open(&db, root).await.unwrap();
    assert_eq!(
        last_thread(&db, root).await.as_deref(),
        Some(first.as_str())
    );
    folders::remember_thread(&db, root, &second).await.unwrap();
    assert_eq!(
        last_thread(&db, root).await.as_deref(),
        Some(second.as_str())
    );

    for foreign in [&elsewhere, &chat] {
        assert!(matches!(
            folders::remember_thread(&db, root, foreign).await,
            Err(AppError::InvalidInput(_))
        ));
    }
    assert_eq!(
        last_thread(&db, root).await.as_deref(),
        Some(second.as_str())
    );

    let mut tx = db.begin_write().await.unwrap();
    sqlx::query("DELETE FROM conversations WHERE id = ?")
        .bind(&second)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(last_thread(&db, root).await, None);
}

struct RefusesToDelete;

#[async_trait::async_trait]
impl folders::FolderThreads for RefusesToDelete {
    async fn delete_thread(&self, _conversation_id: &str) -> lattice_core::shared::Result<()> {
        Err(AppError::Database("injected".into()))
    }
}

/// Crash point of a removal: the index is gone, a thread cannot be deleted.
/// The folder stays listed, so the removal can be asked for again.
#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_cannot_be_deleted_leaves_the_folder_listed_for_another_try() {
    let db = database().await;
    let rig = Rig::new();
    let embedder = FakeEmbedder::new("model-a");
    let manager = rig.manager(&embedder).await;
    let root = rig.project("music", &[("synth.rs", "pub fn voice() {}\n")]);
    open_settled(&manager, &root).await;
    folders::record_open(&db, &text(&root)).await.unwrap();
    thread(&db, Some(root.as_path()), "voices").await;

    let failed = folders::remove(&db, &RefusesToDelete, &manager, &text(&root), true).await;

    assert!(failed.is_err());
    assert_eq!(folders::list(&db, &manager).await.unwrap().folders.len(), 1);
    folders::remove(&db, &RefusesToDelete, &manager, &text(&root), false)
        .await
        .unwrap();
    assert!(folders::list(&db, &manager)
        .await
        .unwrap()
        .folders
        .is_empty());
}
