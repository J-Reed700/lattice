//! Desktop-coupled contextual storage tests (using concrete WebArchiveService).

use crate::features::indexing::engine::storage::context::*;
use lattice_core::domain::value_objects::ContextualizedChunk;
use lattice_core::shared::persistence::Database;
use std::path::Path;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::web::services::archive::WebArchiveService;
    use sqlx::SqlitePool;
    use std::path::PathBuf;

    async fn setup_pool() -> SqlitePool {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .expect("open in-memory db");

        // Foreign keys are enabled in production (see database/connection.rs);
        // without this pragma bad chunk inserts would succeed and dangle.
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&pool)
            .await
            .expect("enable foreign keys");

        pool
    }

    fn chunk(text: &str, index: usize) -> ContextualizedChunk {
        ContextualizedChunk {
            original_content: text.to_string(),
            contextualized_content: format!("ctx: {}", text),
            context_prefix: "ctx: ".to_string(),
            chunk_index: index,
            token_count: text.split_whitespace().count(),
            start_idx: 0,
            end_idx: text.len(),
        }
    }

    async fn count(pool: &SqlitePool, sql: &str) -> i64 {
        sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql))
            .fetch_one(pool)
            .await
            .expect("count query")
    }

    /// Re-indexing a modified file binds its chunks to the row's own id, so the
    /// stale chunks are replaced rather than left serving pre-edit content.
    #[tokio::test]
    async fn reindexing_a_modified_file_replaces_its_chunks() {
        let pool = setup_pool().await;
        let db = Database::new(pool.clone());
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("note.md");
        let archive = WebArchiveService::with_base_dir(dir.path().join("web-archive"));

        std::fs::write(&path, "first version").expect("write file");
        let first_id = store_document_with_context(
            &db,
            &archive,
            &path,
            "text/markdown",
            vec![chunk("first version", 0)],
            vec![vec![0.1, 0.2, 0.3, 0.4]],
        )
        .await
        .expect("initial index should succeed");

        assert_eq!(count(&pool, "SELECT COUNT(*) FROM documents").await, 1);
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM text_chunks").await, 1);

        // Modify and re-index the same path.
        std::fs::write(&path, "second version, longer").expect("rewrite file");
        let second_id = store_document_with_context(
            &db,
            &archive,
            &path,
            "text/markdown",
            vec![chunk("second version, longer", 0), chunk("extra chunk", 1)],
            vec![vec![0.5, 0.6, 0.7, 0.8], vec![0.9, 1.0, 1.1, 1.2]],
        )
        .await
        .expect("re-index must succeed, not raise a foreign-key violation");

        assert_eq!(
            first_id, second_id,
            "re-indexing the same path must stay on the same document row"
        );
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM documents").await,
            1,
            "re-index must not create a second document row"
        );

        // Old chunks gone, new chunks present, all bound to the surviving row.
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM text_chunks").await,
            2,
            "stale chunks must be replaced, not accumulated"
        );
        let orphaned = sqlx::query_scalar::<_, i64>(
            "SELECT COUNT(*) FROM text_chunks WHERE document_id NOT IN (SELECT id FROM documents)",
        )
        .fetch_one(&pool)
        .await
        .expect("orphan check");
        assert_eq!(orphaned, 0, "every chunk must reference a real document");

        let surviving: String =
            sqlx::query_scalar("SELECT content FROM text_chunks ORDER BY chunk_index LIMIT 1")
                .fetch_one(&pool)
                .await
                .expect("read chunk");
        assert_eq!(
            surviving, "second version, longer",
            "search must see the edited content, not the original"
        );
    }

    /// Embeddings must survive the same round trip and stay decodable through
    /// the shared codec.
    #[tokio::test]
    async fn reindexing_rewrites_embeddings_in_the_canonical_encoding() {
        let pool = setup_pool().await;
        let db = Database::new(pool.clone());
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("note.md");
        let archive = WebArchiveService::with_base_dir(dir.path().join("web-archive"));

        std::fs::write(&path, "v1").expect("write file");
        store_document_with_context(
            &db,
            &archive,
            &path,
            "text/markdown",
            vec![chunk("v1", 0)],
            vec![vec![0.1, 0.2, 0.3, 0.4]],
        )
        .await
        .expect("initial index");

        std::fs::write(&path, "v2").expect("rewrite file");
        store_document_with_context(
            &db,
            &archive,
            &path,
            "text/markdown",
            vec![chunk("v2", 0)],
            vec![vec![0.5, 0.6, 0.7, 0.8]],
        )
        .await
        .expect("re-index");

        let blob: Vec<u8> = sqlx::query_scalar("SELECT embedding FROM text_embeddings")
            .fetch_one(&pool)
            .await
            .expect("read embedding");

        let decoded =
            lattice_core::shared::persistence::embedding_encoding::decode_embedding(&blob)
                .expect("embedding must decode");
        assert_eq!(decoded, vec![0.5, 0.6, 0.7, 0.8]);
    }

    fn write_file_beside_metadata(dir: &Path, name: &str, metadata: &str) -> PathBuf {
        std::fs::create_dir_all(dir).expect("directory");
        let path = dir.join(name);
        std::fs::write(&path, "body").expect("write file");
        std::fs::write(dir.join("metadata.json"), metadata).expect("write metadata");
        path
    }

    #[tokio::test]
    async fn a_file_beside_a_metadata_file_outside_the_archive_keeps_its_file_name() {
        let root = tempfile::tempdir().expect("temp dir");
        let archive = WebArchiveService::with_base_dir(root.path().join("web-archive"));
        let path = write_file_beside_metadata(
            &root.path().join("notes"),
            "note.md",
            r#"{"title": "Not An Article"}"#,
        );

        let facts = read_document_facts(&archive, &path).await.expect("facts");

        assert_eq!(facts.file_name, "note.md");
    }

    #[tokio::test]
    async fn an_article_in_the_archive_is_named_by_its_saved_title() {
        let root = tempfile::tempdir().expect("temp dir");
        let base = root.path().join("web-archive");
        let archive = WebArchiveService::with_base_dir(base.clone());
        let path = write_file_beside_metadata(
            &base.join("example.org").join("essay-1"),
            "article.md",
            r#"{"title": "Saved Title"}"#,
        );

        let facts = read_document_facts(&archive, &path).await.expect("facts");

        assert_eq!(facts.file_name, "Saved Title");
    }
}
