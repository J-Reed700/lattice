use crate::features::search::engine::vector_search::runtime_index::*;
use lattice_core::application::ports::{EmbeddingPort, SearchServiceTrait, VectorSearchPort};
use lattice_core::shared::error::Result;
use lattice_core::shared::persistence::Database;
use lattice_index::vector_index::{USearchVectorIndex, VectorIndexCompression};
use std::sync::Arc;

struct Model(&'static str, usize);
#[async_trait::async_trait]
impl EmbeddingPort for Model {
    fn model_identity(&self) -> String {
        self.0.into()
    }
    fn dimension(&self) -> usize {
        self.1
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
    async fn embed_single(&self, _: &str) -> Result<Vec<f32>> {
        let mut v = vec![0.0; self.1];
        if let Some(first) = v.first_mut() {
            *first = 1.0;
        }
        Ok(v)
    }
    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let mut v = vec![0.0; self.1];
        if let Some(first) = v.first_mut() {
            *first = 1.0;
        }
        Ok(vec![v; texts.len()])
    }
}

async fn database() -> sqlx::SqlitePool {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::query("CREATE TABLE text_chunks (id TEXT PRIMARY KEY, content TEXT, contextualized_content TEXT, document_id TEXT)").execute(&pool).await.unwrap();
    sqlx::query("CREATE TABLE text_embeddings (chunk_id TEXT, model_name TEXT, dimension INTEGER, embedding BLOB)").execute(&pool).await.unwrap();
    sqlx::query("CREATE TABLE embedding_generation_vectors (model_identity TEXT NOT NULL, chunk_id TEXT NOT NULL, content_hash TEXT NOT NULL, embedding BLOB NOT NULL, dimension INTEGER NOT NULL, PRIMARY KEY(model_identity, chunk_id))").execute(&pool).await.unwrap();
    sqlx::query("CREATE TABLE vector_index_state (id INTEGER PRIMARY KEY, write_counter INTEGER NOT NULL DEFAULT 0)").execute(&pool).await.unwrap();
    pool
}

#[tokio::test]
async fn first_download_binds_existing_consumers_and_survives_restart() {
    let pool = database().await;
    let dir = tempfile::tempdir().unwrap();
    let initial = Arc::new(USearchVectorIndex::new(384, None).unwrap());
    let runtime = Arc::new(RuntimeVectorIndex::new(
        initial,
        None,
        dir.path().join("usearch-unconfigured.usearch"),
        VectorIndexCompression::None,
        None,
        Database::new(pool.clone()),
        Arc::default(),
    ));
    // These handles exist before the user downloads their first model.
    let indexing: Arc<dyn VectorSearchPort> = runtime.clone();
    let searching: Arc<dyn SearchServiceTrait> = runtime.clone();
    runtime.bind_first(&Model("sha256:first", 2)).await.unwrap();
    assert_eq!(indexing.dimension(), 2);
    indexing
        .add_embedding_with_content(
            "vector".into(),
            vec![1., 0.],
            "Chicago".into(),
            "chunk".into(),
            "doc".into(),
        )
        .unwrap();
    assert_eq!(searching.search(&[1., 0.], 1).unwrap().len(), 1);
    assert_eq!(indexing.search(&[1., 0.], 1, 0.).unwrap().len(), 1);
    runtime.bind_first(&Model("sha256:first", 2)).await.unwrap();
    assert_eq!(
        indexing.count(),
        1,
        "repeated load must not clear the index"
    );
    assert_eq!(runtime.identity().as_deref(), Some("sha256:first"));
    // Saves are coalesced, as at startup; the manifest writer persists them.
    assert!(runtime
        .persistence()
        .unwrap()
        .flush_if_dirty()
        .await
        .unwrap());
    let reopened =
        USearchVectorIndex::open_or_create(2, dir.path().join("usearch-sha256-first.usearch"))
            .unwrap();
    assert_eq!(reopened.count(), 1);
}

#[tokio::test]
async fn switching_models_hot_rebinds_existing_consumers_and_flushes_previous_generation() {
    use lattice_core::shared::hash::sha256_hex;
    use lattice_core::shared::persistence::embedding_encoding;

    let pool = database().await;
    let dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(RuntimeVectorIndex::new(
        Arc::new(USearchVectorIndex::new(384, None).unwrap()),
        None,
        dir.path().join("usearch-unconfigured.usearch"),
        VectorIndexCompression::None,
        None,
        Database::new(pool.clone()),
        Arc::default(),
    ));
    let indexing: Arc<dyn VectorSearchPort> = runtime.clone();
    let searching: Arc<dyn SearchServiceTrait> = runtime.clone();

    runtime.bind_first(&Model("sha256:first", 2)).await.unwrap();
    let first_persistence = runtime.persistence().unwrap();
    indexing
        .add_embedding_with_content(
            "v1".into(),
            vec![1., 0.],
            "Chicago".into(),
            "c1".into(),
            "doc1".into(),
        )
        .unwrap();
    assert!(runtime.current().is_dirty());

    // Seed prepared generation vectors for the second model (with a different dimension).
    sqlx::query(
        "INSERT INTO text_chunks (id, content, document_id) VALUES ('c2', 'Denver', 'doc2')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
            "INSERT INTO embedding_generation_vectors (model_identity, chunk_id, content_hash, embedding, dimension) VALUES ('sha256:second', 'c2', ?, ?, 4)",
        )
        .bind(sha256_hex("Denver"))
        .bind(embedding_encoding::encode_embedding(&[0., 1., 0., 0.]))
        .execute(&pool)
        .await
        .unwrap();

    runtime
        .bind_first(&Model("sha256:second", 4))
        .await
        .unwrap();
    assert_eq!(runtime.identity().as_deref(), Some("sha256:second"));
    assert_eq!(indexing.dimension(), 4);
    assert_eq!(indexing.count(), 1);
    assert_eq!(searching.search(&[0., 1., 0., 0.], 1).unwrap().len(), 1);

    // Old generation was flushed to disk and its persistence task was stopped on rebind.
    let reopened_first =
        USearchVectorIndex::open_or_create(2, dir.path().join("usearch-sha256-first.usearch"))
            .unwrap();
    assert_eq!(reopened_first.count(), 1);
    assert!(!first_persistence.flush_if_dirty().await.unwrap());

    // Switching back reuses the persisted generation for sha256:first.
    runtime.bind_first(&Model("sha256:first", 2)).await.unwrap();
    assert_eq!(runtime.identity().as_deref(), Some("sha256:first"));
    assert_eq!(indexing.dimension(), 2);
}

#[tokio::test]
async fn failed_preparation_leaves_unconfigured_index_retryable() {
    let pool = database().await;
    let dir = tempfile::tempdir().unwrap();
    let runtime = RuntimeVectorIndex::new(
        Arc::new(USearchVectorIndex::new(384, None).unwrap()),
        None,
        dir.path().join("index"),
        VectorIndexCompression::None,
        None,
        Database::new(pool.clone()),
        Arc::default(),
    );
    sqlx::query("DROP TABLE text_embeddings")
        .execute(&pool)
        .await
        .unwrap();
    assert!(runtime.bind_first(&Model("sha256:first", 2)).await.is_err());
    assert_eq!(runtime.identity(), None);
    assert_eq!(runtime.dimension(), 384);
    sqlx::query("CREATE TABLE text_embeddings (chunk_id TEXT, model_name TEXT, dimension INTEGER, embedding BLOB)").execute(&pool).await.unwrap();
    runtime.bind_first(&Model("sha256:first", 2)).await.unwrap();
    assert_eq!(runtime.dimension(), 2);
}

#[tokio::test]
async fn failed_rebind_preserves_currently_bound_model() {
    let pool = database().await;
    let dir = tempfile::tempdir().unwrap();
    let runtime = RuntimeVectorIndex::new(
        Arc::new(USearchVectorIndex::new(384, None).unwrap()),
        None,
        dir.path().join("usearch-unconfigured.usearch"),
        VectorIndexCompression::None,
        None,
        Database::new(pool.clone()),
        Arc::default(),
    );
    runtime.bind_first(&Model("sha256:first", 2)).await.unwrap();
    runtime
        .add_embedding_with_content(
            "vector".into(),
            vec![1., 0.],
            "Chicago".into(),
            "chunk".into(),
            "doc".into(),
        )
        .unwrap();

    sqlx::query("DROP TABLE text_embeddings")
        .execute(&pool)
        .await
        .unwrap();
    assert!(runtime
        .bind_first(&Model("sha256:second", 4))
        .await
        .is_err());
    assert_eq!(runtime.identity().as_deref(), Some("sha256:first"));
    assert_eq!(runtime.dimension(), 2);
    assert_eq!(runtime.count(), 1);
}

#[tokio::test]
async fn first_bind_opens_the_index_as_startup_would() {
    use lattice_index::vector_index::{manifest_path_for, VectorQuantization};
    let pool = database().await;
    let dir = tempfile::tempdir().unwrap();
    let compression = VectorIndexCompression::truncated(1, VectorQuantization::F32);
    let runtime = RuntimeVectorIndex::new(
        Arc::new(USearchVectorIndex::new(384, None).unwrap()),
        None,
        dir.path().join("usearch-unconfigured-mrl1f32.usearch"),
        compression.clone(),
        None,
        Database::new(pool.clone()),
        Arc::default(),
    );
    runtime.bind_first(&Model("sha256:first", 2)).await.unwrap();
    assert_eq!(runtime.current().compression(), &compression);
    runtime
        .add_embedding_with_content(
            "vector".into(),
            vec![1., 0.],
            "Chicago".into(),
            "chunk".into(),
            "doc".into(),
        )
        .unwrap();
    assert!(
        runtime.current().is_dirty(),
        "saves must be coalesced, not immediate"
    );
    let path = dir.path().join(format!(
        "usearch-{}.usearch",
        generation_name(Some("sha256:first"), &compression)
    ));
    assert!(runtime
        .persistence()
        .unwrap()
        .flush_if_dirty()
        .await
        .unwrap());
    assert!(path.exists());
    assert!(manifest_path_for(&path).exists());
}

#[tokio::test]
async fn same_identity_dimension_change_hot_rebind_does_not_overwrite_rebuilt_index() {
    use lattice_core::shared::hash::sha256_hex;
    use lattice_core::shared::persistence::embedding_encoding;

    let pool = database().await;
    let dir = tempfile::tempdir().unwrap();
    let runtime = Arc::new(RuntimeVectorIndex::new(
        Arc::new(USearchVectorIndex::new(384, None).unwrap()),
        None,
        dir.path().join("usearch-unconfigured.usearch"),
        VectorIndexCompression::None,
        None,
        Database::new(pool.clone()),
        Arc::default(),
    ));

    // Bind identity at dim=2 and mutate so the superseded index is dirty.
    runtime.bind_first(&Model("sha256:same", 2)).await.unwrap();
    let old_persistence = runtime.persistence().unwrap();
    runtime
        .add_embedding_with_content(
            "v1".into(),
            vec![1., 0.],
            "Old".into(),
            "c1".into(),
            "doc1".into(),
        )
        .unwrap();
    assert!(runtime.current().is_dirty());

    // Seed dim=4 vectors under the SAME identity.
    sqlx::query("INSERT INTO text_chunks (id, content, document_id) VALUES ('c2', 'New', 'doc2')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO embedding_generation_vectors (model_identity, chunk_id, content_hash, embedding, dimension) VALUES ('sha256:same', 'c2', ?, ?, 4)",
    )
    .bind(sha256_hex("New"))
    .bind(embedding_encoding::encode_embedding(&[0., 1., 0., 0.]))
    .execute(&pool)
    .await
    .unwrap();

    // Hot-rebind the same identity with a new dimension (4).
    runtime.bind_first(&Model("sha256:same", 4)).await.unwrap();
    assert_eq!(runtime.dimension(), 4);
    assert_eq!(runtime.count(), 1);
    // Superseded persistence must refuse to flush over the new index.
    assert!(!old_persistence.flush_if_dirty().await.unwrap());

    // Reopening at dim=4 from disk must succeed and contain the rebuilt vector.
    let reopened =
        USearchVectorIndex::open_or_create(4, dir.path().join("usearch-sha256-same.usearch"))
            .unwrap();
    assert_eq!(reopened.count(), 1);
}
