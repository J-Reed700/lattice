//! Desktop-only Explorer tests that exercise `Container` wiring (such as
//! `FolderThreads` thread deletion through the live application container).

use super::index::manager::{FolderIndexManager, ManagerConfig};
use super::index::run::Limits;
use super::{folders, repository};
use crate::features::conversation::repository::ConversationRepository;
use crate::features::search::trait_def::HybridSearchUseCaseFactory;
use async_trait::async_trait;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::domain::conversation::MessageRole;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::jobs::JobRuntime;
use lattice_index::passage_index::testing::FakeEmbedder;
use lattice_index::passage_index::EmbedderSource;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

struct Source(Arc<FakeEmbedder>);

#[async_trait]
impl EmbedderSource for Source {
    async fn embedder(&self) -> Option<Arc<dyn EmbeddingPort>> {
        Some(Arc::clone(&self.0) as Arc<dyn EmbeddingPort>)
    }
}

fn text(root: &Path) -> String {
    root.to_string_lossy().into_owned()
}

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

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_folder_keeps_its_threads_unless_asked() {
    let container = crate::tests::common::setup_test_container().await.unwrap();
    let db = container.database().clone();

    let temp = tempfile::tempdir().unwrap();
    let canonical = std::fs::canonicalize(temp.path()).unwrap();
    let base = canonical.join("data").join("folder-index");
    let home = canonical.join("home").join("me");
    std::fs::create_dir_all(&home).unwrap();

    let jobs_pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap();
    let jobs = JobRuntime::with_poll_interval(Database::new(jobs_pool), Duration::from_millis(50));
    let embedder = FakeEmbedder::new("model-a");
    let manager = FolderIndexManager::new(
        ManagerConfig {
            base_dir: base.clone(),
            home: Some(home.clone()),
            limits: Limits {
                batch_size: 4,
                save_every: 8,
            },
            debounce: Duration::from_millis(100),
        },
        Arc::new(Source(embedder)),
        Arc::new(HybridSearchUseCaseFactory),
        Arc::clone(&jobs),
        Arc::default(),
        Arc::default(),
    );
    let failures = jobs.register_all(vec![manager.job_kind()]).await;
    assert!(failures.is_empty(), "{failures:?}");

    let root = home.join("music");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("synth.rs"), "pub fn voice() {}\n").unwrap();
    manager.open(&text(&root)).await.unwrap();
    manager.settled().await;
    folders::record_open(&db, &text(&root)).await.unwrap();

    let voices = thread(&db, Some(root.as_path()), "voices").await;
    let filters = thread(&db, Some(root.as_path()), "filters").await;
    let chat = thread(&db, None, "ordinary").await;

    let index_dirs = || -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = std::fs::read_dir(&base)
            .map(|entries| entries.filter_map(|e| e.ok()).map(|e| e.path()).collect())
            .unwrap_or_default();
        dirs.sort();
        dirs
    };

    // Kept: the index and the row go, closed first; the threads stay bound.
    let deleted = folders::remove(&db, &container, &manager, &text(&root), false)
        .await
        .unwrap();
    assert_eq!(deleted, 0);
    assert!(index_dirs().is_empty());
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
