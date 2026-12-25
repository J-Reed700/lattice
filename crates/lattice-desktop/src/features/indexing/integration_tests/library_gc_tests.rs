//! Desktop-coupled LibraryGc integration tests (using concrete ContentAddressedStorage and MockDocumentRepository).

use crate::features::indexing::library_gc::*;
use crate::infrastructure::storage::{FileIntents, FileStore, IntentKind};
use lattice_core::application::ports::{ContentAddressedStoragePort, DocumentRepositoryPort};
use lattice_core::shared::fs::SweepGate;
use std::sync::Arc;

#[cfg(test)]
pub(crate) mod test_support {
    use crate::infrastructure::storage::FileIntents;
    use lattice_core::shared::persistence::Database;

    /// A migrated in-memory database and the records kept in it.
    pub(crate) async fn file_intents() -> (sqlx::SqlitePool, FileIntents) {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap();
        let intents = FileIntents::new(Database::new(pool.clone()));
        (pool, intents)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infrastructure::persistence::repositories::mocks::MockDocumentRepository;
    use crate::infrastructure::storage::ContentAddressedStorage;
    use lattice_core::application::ports::RepositoryPort;
    use lattice_core::domain::entities::Document;
    use lattice_core::domain::value_objects::{ChunkingStrategy, FileMetadata};
    use lattice_core::shared::types::ValidatedFilePath;
    use std::path::{Path, PathBuf};
    use tempfile::TempDir;
    use tokio::fs;

    /// Import `content` into `storage` and register a document for it.
    async fn import(
        storage: &ContentAddressedStorage,
        source_dir: &Path,
        name: &str,
        content: &str,
    ) -> (String, PathBuf) {
        let source = source_dir.join(name);
        fs::write(&source, content).await.unwrap();
        let blob = storage.import_file(&source).await.unwrap();
        (blob.hash.clone(), blob.path.clone())
    }

    fn open_gate() -> Arc<SweepGate> {
        let gate = SweepGate::default();
        gate.open();
        Arc::new(gate)
    }

    fn document_for(path: &Path, checksum: &str) -> Document {
        let metadata = FileMetadata::new(
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("file.txt")
                .to_string(),
            "text/plain".to_string(),
            16,
            chrono::Utc::now(),
        )
        .unwrap();
        Document::from_file(
            ValidatedFilePath::new(path.to_path_buf()).unwrap(),
            metadata,
            lattice_core::domain::value_objects::Checksum::new(checksum.to_string()).unwrap(),
            "some indexed body text".to_string(),
            ChunkingStrategy::FixedSize { size: 64 },
        )
        .unwrap()
    }

    /// A blob no document references is not garbage on that alone: the
    /// database may be a restored backup, or one that lost rows.
    #[tokio::test]
    async fn sweep_keeps_the_blobs_no_record_names() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());

        let (kept_hash, kept_path) = import(&storage, temp.path(), "kept.txt", "keep me").await;
        let (_, unnamed_path) =
            import(&storage, temp.path(), "unnamed.txt", "no row names me").await;

        documents
            .save(&document_for(&kept_path, &kept_hash))
            .await
            .unwrap();

        let gc = LibraryGc::new(
            Arc::clone(&storage) as Arc<dyn ContentAddressedStoragePort>,
            Arc::clone(&documents) as Arc<dyn DocumentRepositoryPort>,
            open_gate(),
        );
        let report = gc.sweep().await.unwrap();

        assert_eq!(report.removed, 0);
        assert_eq!(report.bytes_freed, 0);
        assert!(kept_path.exists(), "a referenced blob survives the sweep");
        assert!(unnamed_path.exists(), "a blob no record names is kept");
    }

    #[tokio::test]
    async fn sweep_of_an_empty_library_reports_nothing() {
        let temp = TempDir::new().unwrap();
        let gc = LibraryGc::new(
            Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib"))),
            Arc::new(MockDocumentRepository::new()),
            open_gate(),
        );

        assert_eq!(gc.sweep().await.unwrap(), SweepReport::default());
    }

    #[tokio::test]
    async fn a_shut_gate_leaves_every_blob_alone() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let (_, orphan_path) = import(&storage, temp.path(), "orphan.txt", "orphaned blob").await;
        let gc = LibraryGc::new(
            Arc::clone(&storage) as Arc<dyn ContentAddressedStoragePort>,
            Arc::new(MockDocumentRepository::new()),
            Arc::new(SweepGate::default()),
        );

        let report = gc.sweep().await.unwrap();

        assert_eq!(report, SweepReport::default());
        assert!(
            orphan_path.exists(),
            "a shut gate keeps an unreferenced blob"
        );
    }

    #[tokio::test]
    async fn release_frees_a_blob_whose_last_document_is_gone() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());

        let (hash, path) = import(&storage, temp.path(), "paper.txt", "released").await;
        let gc = LibraryGc::new(
            Arc::clone(&storage) as Arc<dyn ContentAddressedStoragePort>,
            Arc::clone(&documents) as Arc<dyn DocumentRepositoryPort>,
            open_gate(),
        );

        assert!(gc.release(&hash).await.unwrap().was_removed());
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn release_keeps_a_blob_another_document_still_shares() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());

        let (hash, path) = import(&storage, temp.path(), "paper.txt", "shared content").await;
        // A second document still points at the same content.
        documents.save(&document_for(&path, &hash)).await.unwrap();

        let gc = LibraryGc::new(
            Arc::clone(&storage) as Arc<dyn ContentAddressedStoragePort>,
            Arc::clone(&documents) as Arc<dyn DocumentRepositoryPort>,
            open_gate(),
        );

        assert!(!gc.release(&hash).await.unwrap().was_removed());
        assert!(path.exists());
    }

    #[tokio::test]
    async fn release_refuses_a_hash_that_is_not_a_blob_name() {
        let temp = TempDir::new().unwrap();
        let gc = LibraryGc::new(
            Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib"))),
            Arc::new(MockDocumentRepository::new()),
            open_gate(),
        );

        assert!(gc.release("../../etc").await.is_err());
    }

    /// A collector over `storage` and `documents` that keeps its records in a
    /// migrated database of its own.
    async fn recording(
        storage: &Arc<ContentAddressedStorage>,
        documents: &Arc<MockDocumentRepository>,
    ) -> (LibraryGc, FileIntents, sqlx::SqlitePool) {
        let (pool, intents) = test_support::file_intents().await;
        let gc = LibraryGc::new(
            Arc::clone(storage) as Arc<dyn ContentAddressedStoragePort>,
            Arc::clone(documents) as Arc<dyn DocumentRepositoryPort>,
            open_gate(),
        )
        .with_intents(intents.clone());
        (gc, intents, pool)
    }

    /// A record a process that has since ended wrote.
    async fn earlier_record(pool: &sqlx::SqlitePool, kind: IntentKind, hash: &str) {
        sqlx::query(
            "INSERT INTO file_intents (store, kind, name, run_id) \
             VALUES ('library', ?, ?, 'an earlier run')",
        )
        .bind(kind.as_str())
        .bind(hash)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn an_import_whose_record_outlived_its_process_is_collected() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());
        let (gc, intents, pool) = recording(&storage, &documents).await;
        let (hash, path) = import(
            &storage,
            temp.path(),
            "crashed.txt",
            "copied, never committed",
        )
        .await;
        let (_, unnamed) = import(&storage, temp.path(), "unnamed.txt", "no record names me").await;
        earlier_record(&pool, IntentKind::Import, &hash).await;

        let report = gc.sweep().await.unwrap();

        assert_eq!(report.removed, 1);
        assert_eq!(report.unexplained, 1);
        assert!(!path.exists());
        assert!(unnamed.exists());
        assert!(intents
            .pending(FileStore::Library)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn an_import_this_process_is_still_running_is_left_alone() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());
        let (gc, intents, _pool) = recording(&storage, &documents).await;
        let (hash, path) = import(&storage, temp.path(), "running.txt", "being imported").await;
        gc.begin_import(&hash).await.unwrap();

        let report = gc.sweep().await.unwrap();

        assert_eq!(report, SweepReport::default());
        assert!(path.exists());
        assert_eq!(intents.pending(FileStore::Library).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_delete_whose_removal_did_not_finish_is_collected_at_the_next_start() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());
        let (gc, intents, pool) = recording(&storage, &documents).await;
        let (hash, path) = import(&storage, temp.path(), "deleted.txt", "its document went").await;
        earlier_record(&pool, IntentKind::Release, &hash).await;

        let report = gc.sweep().await.unwrap();

        assert_eq!(report.removed, 1);
        assert_eq!(report.bytes_freed, "its document went".len() as u64);
        assert!(!path.exists());
        assert!(intents
            .pending(FileStore::Library)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn a_record_whose_hash_is_referenced_again_is_cleared_and_the_blob_kept() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());
        let (gc, intents, pool) = recording(&storage, &documents).await;
        let (hash, path) = import(&storage, temp.path(), "again.txt", "imported again").await;
        earlier_record(&pool, IntentKind::Release, &hash).await;
        earlier_record(&pool, IntentKind::Import, &hash).await;
        documents.save(&document_for(&path, &hash)).await.unwrap();

        let report = gc.sweep().await.unwrap();

        assert_eq!(report.removed, 0);
        assert_eq!(report.retained, 1);
        assert!(path.exists());
        assert!(intents
            .pending(FileStore::Library)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn release_clears_the_record_of_its_delete_once_the_blob_is_gone() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());
        let (gc, intents, pool) = recording(&storage, &documents).await;
        let (hash, path) = import(&storage, temp.path(), "paper.txt", "released").await;
        earlier_record(&pool, IntentKind::Release, &hash).await;

        assert!(gc.release(&hash).await.unwrap().was_removed());
        assert!(!path.exists());
        assert!(intents
            .pending(FileStore::Library)
            .await
            .unwrap()
            .is_empty());
    }

    #[tokio::test]
    async fn a_failed_import_gives_back_its_blob_and_its_record() {
        let temp = TempDir::new().unwrap();
        let storage = Arc::new(ContentAddressedStorage::with_root(temp.path().join("lib")));
        let documents = Arc::new(MockDocumentRepository::new());
        let (gc, intents, _pool) = recording(&storage, &documents).await;
        let (hash, path) = import(&storage, temp.path(), "failed.txt", "never committed").await;
        let intent = gc.begin_import(&hash).await.unwrap();

        gc.import_failed(&hash, intent).await;

        assert!(!path.exists());
        assert!(intents
            .pending(FileStore::Library)
            .await
            .unwrap()
            .is_empty());
    }
}
