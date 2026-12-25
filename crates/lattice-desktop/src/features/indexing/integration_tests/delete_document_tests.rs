//! Desktop-coupled DeleteDocumentUseCase integration tests.

use crate::features::indexing::use_cases::delete_document::*;
use crate::features::indexing::LibraryGc;
use lattice_core::application::ports::{ContentAddressedStoragePort, VectorSearchPort};
use lattice_core::domain::ports::article_archive::ArticleArchive;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_store::document;
use std::path::Path;
use std::sync::Arc;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::web::mocks::MockWebArchiveService;
    use crate::infrastructure::persistence::repositories::DocumentRepositoryImpl;
    use crate::infrastructure::storage::{ContentAddressedStorage, FileIntents};
    use lattice_core::application::contracts::search::SearchResultRecord;
    use lattice_core::application::contracts::web::CleanArticle;
    use lattice_core::application::ports::DocumentRepositoryPort;
    use parking_lot::Mutex;
    use sqlx::SqlitePool;
    use std::collections::HashSet;
    use std::path::PathBuf;
    use tempfile::TempDir;

    /// Records the keys deletion asks the vector index to drop.
    #[derive(Default)]
    struct RecordingVectorSearch {
        removed: Mutex<Vec<String>>,
    }

    impl VectorSearchPort for RecordingVectorSearch {
        fn search(
            &self,
            _query_embedding: &[f32],
            _top_k: usize,
            _threshold: f32,
        ) -> Result<Vec<SearchResultRecord>> {
            Ok(Vec::new())
        }

        fn search_scoped(
            &self,
            _query_embedding: &[f32],
            _top_k: usize,
            _threshold: f32,
            _allowed_document_ids: Option<&HashSet<String>>,
        ) -> Result<Vec<SearchResultRecord>> {
            Ok(Vec::new())
        }

        fn add_embedding(&self, _id: String, _embedding: Vec<f32>) -> Result<()> {
            Ok(())
        }

        fn remove_embedding(&self, id: &str) -> Result<()> {
            self.removed.lock().push(id.to_string());
            Ok(())
        }

        fn remove_embeddings(&self, ids: &[String]) -> Result<()> {
            self.removed.lock().extend_from_slice(ids);
            Ok(())
        }

        fn clear(&self) -> Result<()> {
            Ok(())
        }

        fn count(&self) -> usize {
            0
        }

        fn dimension(&self) -> usize {
            384
        }
    }

    /// One in-memory database, one library, one archive, wired the way the
    /// container wires them. The repository is the real SQLite one so the
    /// reference count the collector reads reflects the delete that just
    /// committed.
    struct Fixture {
        temp: TempDir,
        library_root: PathBuf,
        library: Arc<ContentAddressedStorage>,
        archive: Arc<MockWebArchiveService>,
        documents: Arc<DocumentRepositoryImpl>,
        vectors: Arc<RecordingVectorSearch>,
        pool: SqlitePool,
        database: Database,
    }

    impl Fixture {
        async fn new() -> Self {
            let temp = TempDir::new().unwrap();
            let library_root = temp.path().join("files");
            let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
                .await
                .unwrap();
            let database = Database::new(pool.clone());

            Self {
                library: Arc::new(ContentAddressedStorage::with_root(library_root.clone())),
                archive: Arc::new(MockWebArchiveService::with_base_dir(
                    temp.path().join("web-archive"),
                )),
                documents: Arc::new(DocumentRepositoryImpl::new(database.clone())),
                vectors: Arc::new(RecordingVectorSearch::default()),
                pool,
                database,
                library_root,
                temp,
            }
        }

        fn use_case(&self) -> DeleteDocumentUseCase {
            let documents = Arc::clone(&self.documents) as Arc<dyn DocumentRepositoryPort>;
            let library = Arc::clone(&self.library) as Arc<dyn ContentAddressedStoragePort>;
            DeleteDocumentUseCase::new(
                Arc::clone(&self.vectors) as Arc<dyn VectorSearchPort>,
                self.database.clone(),
                Arc::clone(&library),
                Arc::new(
                    LibraryGc::new(library, documents, {
                        let gate = lattice_core::shared::fs::SweepGate::default();
                        gate.open();
                        Arc::new(gate)
                    })
                    .with_intents(FileIntents::new(self.database.clone())),
                ),
                Arc::clone(&self.archive) as Arc<dyn ArticleArchive>,
            )
        }

        /// Insert the row directly. Deletion needs a document row and nothing
        /// else, and a document that failed before it was ever chunked has to
        /// be deletable too.
        async fn register(&self, id: &str, path: &Path, checksum: &str) -> String {
            sqlx::query(
                "INSERT INTO documents \
                 (id, file_path, file_name, file_type, mime_type, size_bytes, \
                  modified_at, checksum, status) \
                 VALUES (?1, ?2, ?3, 'txt', 'text/plain', 12, CURRENT_TIMESTAMP, ?4, 'indexed')",
            )
            .bind(id)
            .bind(path.to_string_lossy().to_string())
            .bind(
                path.file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or("file.txt"),
            )
            .bind(checksum)
            .execute(&self.pool)
            .await
            .unwrap();
            id.to_string()
        }

        /// Copy a file into the library and hand back where it landed.
        async fn import(&self, name: &str, content: &str) -> (String, PathBuf) {
            let source = self.temp.path().join(name);
            tokio::fs::write(&source, content).await.unwrap();
            let blob = self.library.import_file(&source).await.unwrap();
            // The import is over; from here only documents keep the blob alive.
            (blob.hash.clone(), blob.path.clone())
        }

        /// The library records left in the database: `(kind, name)`.
        async fn records(&self) -> Vec<(String, String)> {
            sqlx::query_as("SELECT kind, name FROM file_intents WHERE store = 'library'")
                .fetch_all(&self.pool)
                .await
                .unwrap()
        }
    }

    #[tokio::test]
    async fn a_library_blob_is_released_when_its_last_document_goes() {
        let fixture = Fixture::new().await;
        let (hash, blob_path) = fixture.import("paper.txt", "library blob").await;
        fixture.register("doc-1", &blob_path, &hash).await;

        let response = fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .unwrap();

        assert_eq!(response.status, "deleted");
        assert!(!blob_path.exists(), "the blob goes with its last document");
        assert!(!fixture.library_root.join(&hash).exists());
    }

    #[tokio::test]
    async fn the_delete_records_a_blobs_release_until_the_blob_is_gone() {
        let fixture = Fixture::new().await;
        let (hash, blob_path) = fixture.import("paper.txt", "library blob").await;
        fixture.register("doc-1", &blob_path, &hash).await;

        // The record commits in the delete's own transaction.
        let mut tx = fixture.database.begin_write().await.unwrap();
        document::ops::delete_and_release_blob(&mut tx, "doc-1")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(
            fixture.records().await,
            [("release".to_string(), hash.clone())]
        );
        assert!(blob_path.exists(), "the delete alone removes no file");

        // What a start that finds it does.
        fixture
            .use_case()
            .library_gc()
            .release(&hash)
            .await
            .unwrap();
        assert!(!blob_path.exists());
        assert!(fixture.records().await.is_empty());
    }

    #[tokio::test]
    async fn deleting_a_library_document_leaves_no_record_once_its_blob_is_gone() {
        let fixture = Fixture::new().await;
        let (hash, blob_path) = fixture.import("paper.txt", "library blob").await;
        fixture.register("doc-1", &blob_path, &hash).await;

        fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .unwrap();

        assert!(!blob_path.exists());
        assert!(fixture.records().await.is_empty());
    }

    #[tokio::test]
    async fn a_file_lattice_does_not_own_records_no_release() {
        let fixture = Fixture::new().await;
        let note = fixture.temp.path().join("note.md");
        tokio::fs::write(&note, "a note the user owns")
            .await
            .unwrap();
        fixture.register("doc-1", &note, &"a".repeat(64)).await;

        fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .unwrap();

        assert!(fixture.records().await.is_empty());
    }

    #[tokio::test]
    async fn a_shared_library_blob_survives_until_the_last_reference() {
        let fixture = Fixture::new().await;
        let (hash, blob_path) = fixture.import("shared.txt", "shared content").await;
        fixture.register("doc-1", &blob_path, &hash).await;

        // A second row carrying the same checksum: same content, its own name
        // inside the one blob directory. `documents.file_path` is unique, so
        // sharing a blob always looks like this.
        let alias = fixture.library_root.join(&hash).join("alias.txt");
        tokio::fs::write(&alias, "shared content").await.unwrap();
        fixture.register("doc-2", &alias, &hash).await;

        fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .unwrap();

        assert!(
            blob_path.exists(),
            "the second document still references this content"
        );
        assert!(alias.exists());

        fixture
            .use_case()
            .execute("doc-2".to_string())
            .await
            .unwrap();

        assert!(!blob_path.exists(), "the last reference took it with it");
        assert!(!fixture.library_root.join(&hash).exists());
    }

    #[tokio::test]
    async fn a_file_lattice_does_not_own_is_left_alone() {
        let fixture = Fixture::new().await;
        let vault = fixture.temp.path().join("vault");
        tokio::fs::create_dir_all(&vault).await.unwrap();
        let note = vault.join("note.md");
        tokio::fs::write(&note, "a note the user owns")
            .await
            .unwrap();

        fixture.register("doc-1", &note, &"a".repeat(64)).await;
        fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .unwrap();

        assert!(note.exists(), "a user's own file is never deleted");
    }

    #[tokio::test]
    async fn a_web_article_is_deleted_through_the_archive() {
        let fixture = Fixture::new().await;
        let article = fixture
            .archive
            .base_dir()
            .join("example.com")
            .join("post.md");
        fixture.archive.set_article(
            article.clone(),
            CleanArticle {
                title: "Post".to_string(),
                author: None,
                content: "<p>Post</p>".to_string(),
                text_content: "Post".to_string(),
                word_count: 1,
                reading_time_minutes: 1,
                published_date: None,
                excerpt: None,
            },
        );

        fixture.register("doc-1", &article, &"b".repeat(64)).await;
        fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .unwrap();

        assert!(
            !fixture.archive.contains(&article),
            "the archive was asked to delete the article"
        );
    }

    #[tokio::test]
    async fn deleting_a_document_that_is_not_there_is_an_error() {
        let fixture = Fixture::new().await;

        let result = fixture.use_case().execute("missing-doc".to_string()).await;

        assert!(matches!(result, Err(AppError::NotFound(_))));
    }

    #[tokio::test]
    async fn a_checksum_that_is_not_a_blob_hash_never_reaches_the_filesystem() {
        let fixture = Fixture::new().await;
        // A library path whose checksum column is garbage: the collector must
        // refuse the hash rather than guess, and the delete must still succeed.
        let (_hash, blob_path) = fixture.import("odd.txt", "odd content").await;
        fixture.register("doc-1", &blob_path, "not-a-hash").await;

        let response = fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .unwrap();

        assert_eq!(response.status, "deleted");
        assert!(
            blob_path.exists(),
            "an unusable checksum leaves the blob for the startup sweep"
        );
    }

    #[tokio::test]
    async fn checksum_lookup_does_not_need_the_aggregate() {
        // A document that never produced a chunk cannot be loaded as an
        // aggregate; it must still be deletable.
        let fixture = Fixture::new().await;
        let (hash, blob_path) = fixture.import("pending.txt", "never chunked").await;
        fixture.register("doc-1", &blob_path, &hash).await;

        assert_eq!(
            fixture
                .documents
                .find_checksum_by_id("doc-1")
                .await
                .unwrap(),
            hash
        );
        assert!(fixture
            .use_case()
            .execute("doc-1".to_string())
            .await
            .is_ok());
    }
}
