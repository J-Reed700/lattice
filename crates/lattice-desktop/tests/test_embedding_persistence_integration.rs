//! Integration Tests: Embedding Persistence
//!
//! Exercises the real production indexing, embedding persistence, USearch vector index,
//! reindexing, and deletion pipeline end-to-end:
//! - Embeddings stored in SQLite (`text_embeddings`) and published to `USearchVectorIndex`
//! - Stored embedding dimensions, encoding, model identity, and unit-norm validity
//! - Dense vector similarity search and hybrid search via `HybridSearchUseCase`
//! - Reindexing replaces persisted embeddings and evicts stale USearch vectors
//! - Document deletion via `DeleteDocumentUseCase` removes chunks, embeddings, FTS5 rows,
//!   USearch vectors, and the content-addressed library blob

#[path = "common/slice_helpers.rs"]
mod slice_helpers;

use anyhow::{anyhow, Result};
use lattice::features::embedding::repository::EmbeddingRepository;
use lattice::features::indexing::content_extraction_adapter::ContentExtractionAdapter;
use lattice::features::indexing::dto::{
    ChunkingStrategyDto, IndexFileRequestDto, IndexFileResponseDto,
};
use lattice::features::indexing::engine::extraction::{ContentExtractor, ExtractionWorkers};
use lattice::features::indexing::use_cases::{
    DeleteDocumentUseCase, IndexFileUseCase, ReindexDocumentUseCase,
};
use lattice::features::indexing::LibraryGc;
use lattice::features::search::engine::text_search::SqliteTextSearch;
use lattice::features::search::use_cases::HybridSearchUseCase;
use lattice::infrastructure::file_system::SecureFileStorage;
use lattice::infrastructure::persistence::repositories::{ChunkRepository, DocumentRepositoryImpl};
use lattice::infrastructure::storage::{ContentAddressedStorage, FileIntents};
use lattice::infrastructure::vector_index::USearchVectorIndex;
use lattice_core::application::contracts::search::{SearchModeDto, SearchRequestDto};
use lattice_core::application::ports::{
    ChunkRepositoryPort, ContentAddressedStoragePort, ContentExtractionPort,
    DocumentRepositoryPort, EmbeddingPort, EmbeddingRepositoryPort, FileStoragePort,
    TextSearchPort, VectorSearchPort,
};
use lattice_core::shared::fs::SweepGate;
use lattice_core::shared::persistence::embedding_encoding::decode_embedding;
use lattice_core::shared::persistence::Database;
use slice_helpers::{HashedTextEmbedder, NonWebArchive, DEFAULT_EMBEDDING_DIM as EMBEDDING_DIM};
use sqlx::{Row, SqlitePool};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tempfile::TempDir;

const MODEL_IDENTITY: &str = "test-hashed-ngram-384";

struct TestContext {
    temp_dir: TempDir,
    pool: SqlitePool,
    vector_index: Arc<USearchVectorIndex>,
    index_file: IndexFileUseCase,
    reindex_document: ReindexDocumentUseCase,
    delete_document: DeleteDocumentUseCase,
    hybrid_search: HybridSearchUseCase,
}

impl TestContext {
    async fn new() -> Result<Self> {
        let temp_dir = tempfile::tempdir()?;
        let db_path = temp_dir.path().join("test.db");
        let library_root = temp_dir.path().join("library");
        let index_path = temp_dir.path().join("vectors").join("test.usearch");
        fs::create_dir_all(&library_root)?;

        lattice_core::shared::testing::sqlite::write_migrated(&db_path).await?;
        let pool = SqlitePool::connect_with(lattice_core::shared::testing::sqlite::file_options(
            &db_path,
        ))
        .await?;
        let database = Database::new(pool.clone());

        let cas = Arc::new(ContentAddressedStorage::with_root(library_root));
        let file_storage = Arc::new(SecureFileStorage::new()) as Arc<dyn FileStoragePort>;
        let content_extractor = Arc::new(
            ContentExtractionAdapter::new()
                .with_extractor(ContentExtractor::new().with_workers(ExtractionWorkers::new())),
        ) as Arc<dyn ContentExtractionPort>;
        let embedder = Arc::new(HashedTextEmbedder::new(EMBEDDING_DIM, MODEL_IDENTITY))
            as Arc<dyn EmbeddingPort>;
        let doc_repo = Arc::new(DocumentRepositoryImpl::new(database.clone()));
        let chunk_repo =
            Arc::new(ChunkRepository::new(database.clone())) as Arc<dyn ChunkRepositoryPort>;
        let embedding_repo = Arc::new(EmbeddingRepository::new(database.clone()))
            as Arc<dyn EmbeddingRepositoryPort>;
        let vector_index = Arc::new(USearchVectorIndex::open_or_create(
            EMBEDDING_DIM,
            index_path,
        )?);
        let vector_port = Arc::clone(&vector_index) as Arc<dyn VectorSearchPort>;
        let text_search =
            Arc::new(SqliteTextSearch::new(database.clone())) as Arc<dyn TextSearchPort>;

        let sweep_gate = Arc::new(SweepGate::default());
        sweep_gate.open();
        let library_gc = Arc::new(
            LibraryGc::new(
                Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
                Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
                sweep_gate,
            )
            .with_intents(FileIntents::new(database.clone())),
        );

        let index_file = IndexFileUseCase::new(
            Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
            Arc::clone(&file_storage),
            Arc::clone(&content_extractor),
            Arc::clone(&embedder),
            Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
            embedding_repo,
            database.clone(),
        )
        .with_vector_search(Arc::clone(&vector_port))
        .with_library_gc(Arc::clone(&library_gc));

        let reindex_document = ReindexDocumentUseCase::new(
            file_storage,
            Arc::clone(&embedder),
            Arc::clone(&doc_repo) as Arc<dyn DocumentRepositoryPort>,
            database.clone(),
            Arc::clone(&vector_port),
        )
        .with_content_extractor(content_extractor);

        let delete_document = DeleteDocumentUseCase::new(
            Arc::clone(&vector_port),
            database.clone(),
            Arc::clone(&cas) as Arc<dyn ContentAddressedStoragePort>,
            library_gc,
            Arc::new(NonWebArchive),
        );

        let hybrid_search = HybridSearchUseCase::new(embedder, vector_port, text_search)
            .with_chunk_repository(chunk_repo);

        Ok(Self {
            temp_dir,
            pool,
            vector_index,
            index_file,
            reindex_document,
            delete_document,
            hybrid_search,
        })
    }

    async fn index_file(&self, path: &Path) -> Result<IndexFileResponseDto> {
        Ok(self
            .index_file
            .execute(IndexFileRequestDto {
                path: path.to_string_lossy().into_owned(),
                chunking_strategy: ChunkingStrategyDto::Semantic { max_tokens: 512 },
                tags: None,
                metadata: None,
                space_id: None,
            })
            .await?)
    }
}

fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b.iter()).map(|(x, y)| x * y).sum();
    let norm_a = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let norm_b = b.iter().map(|y| y * y).sum::<f32>().sqrt();
    if norm_a <= f32::EPSILON || norm_b <= f32::EPSILON {
        0.0
    } else {
        dot / (norm_a * norm_b)
    }
}

async fn get_document_embeddings(pool: &SqlitePool, doc_id: &str) -> Result<Vec<Vec<f32>>> {
    let rows = sqlx::query(
        r#"
        SELECT e.embedding
        FROM text_embeddings e
        JOIN text_chunks c ON e.chunk_id = c.id
        WHERE c.document_id = ?
        ORDER BY c.chunk_index
        "#,
    )
    .bind(doc_id)
    .fetch_all(pool)
    .await?;

    let mut embeddings = Vec::with_capacity(rows.len());
    for row in rows {
        let bytes: Vec<u8> = row.try_get("embedding")?;
        embeddings.push(decode_embedding(&bytes)?);
    }

    Ok(embeddings)
}

#[tokio::test]
async fn test_embeddings_persisted_after_indexing() -> Result<()> {
    let ctx = TestContext::new().await?;

    let test_content = r#"
# Machine Learning Fundamentals

Machine learning is a subset of artificial intelligence that focuses on
building systems that learn from data. The goal is to enable computers to
learn automatically without human intervention.

## Types of Machine Learning

1. Supervised Learning - learns from labeled data
2. Unsupervised Learning - finds patterns in unlabeled data
3. Reinforcement Learning - learns through trial and error

Each type has different applications and use cases in industry.
    "#;

    let test_file = ctx.temp_dir.path().join("ml_fundamentals.md");
    fs::write(&test_file, test_content)?;

    let response = ctx.index_file(&test_file).await?;
    let doc_id = response.document_id;
    assert_eq!(response.status, "imported");

    let doc_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM documents WHERE id = ? AND status = 'indexed'")
            .bind(&doc_id)
            .fetch_one(&ctx.pool)
            .await?;
    assert_eq!(doc_count, 1, "Indexed document row should exist");

    let chunk_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM text_chunks WHERE document_id = ?")
            .bind(&doc_id)
            .fetch_one(&ctx.pool)
            .await?;
    assert!(
        chunk_count > 0,
        "Should have at least one chunk, found {chunk_count}"
    );
    assert_eq!(chunk_count, i64::try_from(response.chunks_created)?);

    let embedding_count: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM text_embeddings e
        JOIN text_chunks c ON e.chunk_id = c.id
        WHERE c.document_id = ?
        "#,
    )
    .bind(&doc_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(
        embedding_count, chunk_count,
        "Every chunk should have an embedding: {chunk_count} chunks vs {embedding_count} embeddings"
    );

    let null_embeddings: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM text_embeddings e
        JOIN text_chunks c ON e.chunk_id = c.id
        WHERE c.document_id = ? AND (e.embedding IS NULL OR length(e.embedding) = 0)
        "#,
    )
    .bind(&doc_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert_eq!(null_embeddings, 0, "No embeddings should be null or empty");

    assert_eq!(
        ctx.vector_index.count(),
        response.chunks_created,
        "USearch index should hold one published vector per chunk"
    );

    Ok(())
}

#[tokio::test]
async fn test_embedding_dimensions_correct() -> Result<()> {
    let ctx = TestContext::new().await?;

    let test_file = ctx.temp_dir.path().join("test_dimensions.txt");
    fs::write(
        &test_file,
        "This is a test document for embedding dimension verification.",
    )?;

    let response = ctx.index_file(&test_file).await?;
    let expected_bytes = EMBEDDING_DIM * 4;

    assert_eq!(ctx.vector_index.dimension(), EMBEDDING_DIM);

    let rows = sqlx::query(
        r#"
        SELECT e.embedding, e.model_name, e.dimension
        FROM text_embeddings e
        JOIN text_chunks c ON e.chunk_id = c.id
        WHERE c.document_id = ?
        "#,
    )
    .bind(&response.document_id)
    .fetch_all(&ctx.pool)
    .await?;

    assert!(!rows.is_empty(), "Should have at least one embedding");

    for row in rows {
        let embedding_bytes: Vec<u8> = row.try_get("embedding")?;
        let model_name: String = row.try_get("model_name")?;
        let recorded_dim: i64 = row.try_get("dimension")?;

        assert_eq!(model_name, MODEL_IDENTITY);
        assert_eq!(recorded_dim, i64::try_from(EMBEDDING_DIM)?);
        assert_eq!(
            embedding_bytes.len(),
            expected_bytes,
            "Embedding byte length should be {expected_bytes} ({EMBEDDING_DIM}x4 bytes)"
        );

        let floats = decode_embedding(&embedding_bytes)?;
        assert_eq!(floats.len(), EMBEDDING_DIM);

        let non_zero_count = floats.iter().filter(|&&f| f != 0.0).count();
        assert!(
            non_zero_count > EMBEDDING_DIM / 2,
            "Embedding should have populated coordinates, found {non_zero_count}/{EMBEDDING_DIM}"
        );
        assert!(
            floats.iter().all(|f| f.is_finite()),
            "Embedding must not contain NaN or infinite values"
        );
        let l2_norm = floats.iter().map(|f| f * f).sum::<f32>().sqrt();
        assert!(
            (l2_norm - 1.0).abs() < 1e-3,
            "Stored embedding should be L2-normalized, got norm {l2_norm}"
        );
    }

    Ok(())
}

#[tokio::test]
async fn test_vector_search_returns_results() -> Result<()> {
    let ctx = TestContext::new().await?;

    let python_file = ctx.temp_dir.path().join("python.md");
    fs::write(
        &python_file,
        "Python programming language for data science and machine learning",
    )?;
    let rust_file = ctx.temp_dir.path().join("rust.md");
    fs::write(
        &rust_file,
        "Rust systems programming language with memory safety guarantees",
    )?;
    let js_file = ctx.temp_dir.path().join("javascript.md");
    fs::write(
        &js_file,
        "JavaScript for web development and frontend applications",
    )?;

    let python_doc = ctx.index_file(&python_file).await?;
    let _rust_doc = ctx.index_file(&rust_file).await?;
    let _js_doc = ctx.index_file(&js_file).await?;

    // Pure dense vector search through USearchVectorIndex via HybridSearchUseCase.
    let vector_response = ctx
        .hybrid_search
        .execute(SearchRequestDto {
            query: "machine learning programming".to_owned(),
            limit: Some(10),
            threshold: Some(0.15),
            mode: SearchModeDto::Vector,
        })
        .await?;

    assert!(
        !vector_response.results.is_empty(),
        "USearch vector search should return results"
    );

    for result in &vector_response.results {
        assert!(
            result.score > 0.0 && result.score <= 1.0,
            "Cosine similarity score should lie in (0.0, 1.0], got {}",
            result.score
        );
    }

    let top_vector = vector_response
        .results
        .first()
        .ok_or_else(|| anyhow!("expected at least one vector search hit"))?;
    assert_eq!(
        top_vector.document_id.as_deref(),
        Some(python_doc.document_id.as_str()),
        "Top vector result should be python.md"
    );
    assert!(top_vector.content.contains("machine learning"));

    // Full hybrid search (vector + FTS5 BM25 fusion) agrees on top-1.
    let hybrid_response = ctx
        .hybrid_search
        .execute(SearchRequestDto::hybrid("machine learning programming", 5))
        .await?;
    let top_hybrid = hybrid_response
        .results
        .first()
        .ok_or_else(|| anyhow!("expected at least one hybrid search hit"))?;
    assert_eq!(
        top_hybrid.document_id.as_deref(),
        Some(python_doc.document_id.as_str())
    );

    Ok(())
}

#[tokio::test]
async fn test_reindexing_updates_embeddings() -> Result<()> {
    let ctx = TestContext::new().await?;

    let test_file = ctx.temp_dir.path().join("mutable_doc.txt");
    fs::write(
        &test_file,
        "Feline grooming habits, canine agility courses, veterinary clinic schedules, and kennel nutrition.",
    )?;

    let indexed = ctx.index_file(&test_file).await?;
    let doc_id = indexed.document_id.clone();

    let original_embeddings = get_document_embeddings(&ctx.pool, &doc_id).await?;
    let orig_vec = original_embeddings
        .first()
        .ok_or_else(|| anyhow!("should have original embedding"))?;

    // Modify the indexed document's stored file on disk to a completely different topic.
    fs::write(
        Path::new(&indexed.file_path),
        "Quantum entanglement experiments, relativistic spacetime curvature, muon decay detectors, and synchrotron optics.",
    )?;

    let reindexed = ctx.reindex_document.execute(doc_id.clone()).await?;
    assert_eq!(reindexed.status, "reindexed");

    let new_embeddings = get_document_embeddings(&ctx.pool, &doc_id).await?;
    let new_vec = new_embeddings
        .first()
        .ok_or_else(|| anyhow!("should have updated embedding after reindex"))?;

    assert_eq!(new_embeddings.len(), reindexed.chunks_created);
    assert_eq!(ctx.vector_index.count(), reindexed.chunks_created);

    let similarity = cosine_similarity(orig_vec, new_vec);
    assert!(
        similarity < 0.5,
        "Reindexed embedding for an unrelated topic should diverge from original (cosine={similarity})"
    );

    // USearch vector search reflects the updated topic and drops the old one.
    let new_topic_hits = ctx
        .hybrid_search
        .execute(SearchRequestDto {
            query: "quantum entanglement relativistic spacetime".to_owned(),
            limit: Some(5),
            threshold: Some(0.15),
            mode: SearchModeDto::Vector,
        })
        .await?;
    assert_eq!(
        new_topic_hits
            .results
            .first()
            .and_then(|r| r.document_id.as_deref()),
        Some(doc_id.as_str())
    );

    let stale_topic_hits = ctx
        .hybrid_search
        .execute(SearchRequestDto::hybrid(
            "feline canine veterinary kennel",
            5,
        ))
        .await?;
    assert!(
        stale_topic_hits.results.is_empty(),
        "Stale topic must no longer match after reindex"
    );

    Ok(())
}

#[tokio::test]
async fn test_embedding_deletion_on_document_delete() -> Result<()> {
    let ctx = TestContext::new().await?;

    let test_file = ctx.temp_dir.path().join("deletable.txt");
    fs::write(
        &test_file,
        "This archival document about paleobotany will be deleted through DeleteDocumentUseCase.",
    )?;

    let indexed = ctx.index_file(&test_file).await?;
    let doc_id = indexed.document_id.clone();
    let blob_path = PathBuf::from(&indexed.file_path);
    assert!(blob_path.exists());

    let embedding_count_before: i64 = sqlx::query_scalar(
        r#"
        SELECT COUNT(*) FROM text_embeddings e
        JOIN text_chunks c ON e.chunk_id = c.id
        WHERE c.document_id = ?
        "#,
    )
    .bind(&doc_id)
    .fetch_one(&ctx.pool)
    .await?;
    assert!(
        embedding_count_before > 0,
        "Should have embeddings before deletion"
    );
    assert!(
        ctx.vector_index.count() > 0,
        "USearch index should hold vectors before deletion"
    );

    let chunk_ids: Vec<String> =
        sqlx::query_scalar("SELECT id FROM text_chunks WHERE document_id = ?")
            .bind(&doc_id)
            .fetch_all(&ctx.pool)
            .await?;
    assert!(!chunk_ids.is_empty(), "Should have chunks before deletion");

    let deleted = ctx.delete_document.execute(doc_id.clone()).await?;
    assert_eq!(deleted.status, "deleted");

    let doc_exists: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM documents WHERE id = ?")
        .bind(&doc_id)
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(doc_exists, 0, "Document row should be deleted");

    let chunks_exist: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM text_chunks WHERE document_id = ?")
            .bind(&doc_id)
            .fetch_one(&ctx.pool)
            .await?;
    assert_eq!(chunks_exist, 0, "Chunks should be deleted");

    for chunk_id in &chunk_ids {
        let embedding_exists: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM text_embeddings WHERE chunk_id = ?")
                .bind(chunk_id)
                .fetch_one(&ctx.pool)
                .await?;
        assert_eq!(
            embedding_exists, 0,
            "Embedding for chunk {chunk_id} should be deleted"
        );
    }

    let fts_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM chunks_fts")
        .fetch_one(&ctx.pool)
        .await?;
    assert_eq!(fts_count, 0, "FTS5 entries should be cleaned up on delete");
    assert_eq!(
        ctx.vector_index.count(),
        0,
        "USearch vectors should be evicted on delete"
    );
    assert!(
        !blob_path.exists(),
        "Imported library blob should be released on delete"
    );

    let search_after_delete = ctx
        .hybrid_search
        .execute(SearchRequestDto::hybrid("paleobotany archival document", 5))
        .await?;
    assert!(
        search_after_delete.results.is_empty(),
        "Search should return no hits after document deletion"
    );

    Ok(())
}
