//! Integration tests for the corpus-shape pipeline.
//!
//! These exercise the full RunClusteringUseCase against:
//! - in-memory SQLite (real schema, real repository),
//! - mock document + embedding repositories (from `support::mocks`),
//! - a programmable mock LLM (counts calls; always returns predictable JSON).
//!
//! Scope:
//!
//! - 5.3.1 — clustering end-to-end on a 3-blob synthetic lattice.
//! - 5.3.3 — re-running on identical input makes zero LLM calls.
//! - 5.3.4 — round-trip through SQLite preserves all fields.

#![cfg(test)]

use std::sync::Arc;

use async_trait::async_trait;
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use parking_lot::Mutex;
use sqlx::SqlitePool;

use crate::features::corpus_shape::clustering::ClusteringParams;
use crate::features::corpus_shape::entity::LabelSource;
use crate::features::corpus_shape::labeling::RepresentativeDoc;
use crate::features::corpus_shape::repository::{ClusterRepositoryPort, SqliteClusterRepository};
use crate::features::corpus_shape::use_cases::run_clustering::DocumentContentPreviewPort;
use crate::features::corpus_shape::use_cases::RunClusteringUseCase;
use crate::features::embedding::mock_repository::MockEmbeddingRepository;
use crate::infrastructure::persistence::repositories::mocks::MockDocumentRepository;
use lattice_core::application::factories::ChecksumFactory;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use lattice_core::application::ports::{DocumentRepositoryPort, LLMPort};
use lattice_core::domain::entities::Document;
use lattice_core::domain::entities::Embedding as EmbeddingEntity;
use lattice_core::domain::models::embedding_defaults::DEFAULT_EMBEDDING_MODEL_NAME;
use lattice_core::shared::error::Result;
use lattice_core::shared::types::{ChunkId, ValidatedFilePath};

struct CountingMockLlm {
    calls: Arc<Mutex<usize>>,
}

impl CountingMockLlm {
    fn new() -> Self {
        Self {
            calls: Arc::new(Mutex::new(0)),
        }
    }
    fn counter(&self) -> Arc<Mutex<usize>> {
        Arc::clone(&self.calls)
    }
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for CountingMockLlm {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        Ok(CompletionResponse::from_text(
            self.respond(request.user_text()).await?,
        ))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for CountingMockLlm {
    fn model_name(&self) -> &str {
        "mock-llm"
    }

    fn max_context_tokens(&self) -> usize {
        4096
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for CountingMockLlm {
    fn count_tokens(&self, text: &str) -> usize {
        text.len() / 4
    }
}

impl lattice_core::application::ports::BackendTelemetry for CountingMockLlm {}

impl lattice_core::application::ports::PromptCacheControl for CountingMockLlm {}
impl CountingMockLlm {
    async fn respond(&self, _prompt: &str) -> Result<String> {
        *self.calls.lock() += 1;
        Ok(r#"{"label":"Mock Cluster","description":"A mocked description."}"#.to_string())
    }
}

struct StubPreview;

#[async_trait]
impl DocumentContentPreviewPort for StubPreview {
    async fn preview(
        &self,
        document_id: &str,
        _max_chars: usize,
    ) -> Result<Option<RepresentativeDoc>> {
        Ok(Some(RepresentativeDoc {
            title: format!("doc-title-{}", document_id),
            content_preview: format!("Preview content for {}", document_id),
        }))
    }
}

async fn fresh_sqlite_pool() -> SqlitePool {
    lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap()
}

fn make_document(id: &str, file_name: &str) -> Document {
    let path = ValidatedFilePath::new(std::path::PathBuf::from(format!(
        "/tmp/corpus-shape-tests/{}",
        file_name
    )))
    .unwrap();
    let checksum = ChecksumFactory::from_bytes(file_name.as_bytes()).unwrap();
    let now = Utc::now();
    Document::with_id(lattice_core::domain::entities::document::StoredDocument {
        id: lattice_core::shared::types::DocumentId::from(id.to_string()),
        file_path: path,
        file_name: file_name.to_string(),
        file_type: None,
        mime_type: "text/plain".to_string(),
        size_bytes: 1024,
        modified_at: now,
        indexed_at: now,
        checksum,
        status: lattice_core::domain::entities::document::DocumentStatus::Indexed,
        error_message: None,
        language: lattice_core::domain::entities::document::Language::default(),
        category: lattice_core::domain::entities::document::Category::default(),
        quality_score: 0.5,
        access_count: 0,
        last_accessed_at: None,
        word_count: 0,
        content: String::new(),
    })
}

/// Seed the 3-blob synthetic lattice: 15 docs per blob + 3 stragglers.
///
/// Returns a pool with document + embedding rows populated via mock repos
/// (real SQLite holds the cluster_runs tables; embeddings are in-memory).
async fn seed_three_blob_vault() -> (
    Database,
    Arc<MockDocumentRepository>,
    Arc<MockEmbeddingRepository>,
) {
    let db = Database::new(fresh_sqlite_pool().await);
    let doc_repo = Arc::new(MockDocumentRepository::new());
    let emb_repo = Arc::new(MockEmbeddingRepository::new());

    let centers = [
        vec![0.0_f32, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        vec![10.0_f32, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0, 10.0],
        vec![-10.0_f32, 10.0, -10.0, 10.0, -10.0, 10.0, -10.0, 10.0],
    ];
    let per_blob = 15;

    for (bi, center) in centers.iter().enumerate() {
        for pi in 0..per_blob {
            let doc_id = format!("doc-{}-{}", bi, pi);
            let file_name = format!("file-{}-{}.txt", bi, pi);

            // Doc row.
            doc_repo.add_document(make_document(&doc_id, &file_name));

            // One chunk per doc + one embedding per chunk.
            let chunk_id = format!("chunk-{}", doc_id);
            emb_repo.register_chunk_document(&chunk_id, &doc_id);

            let seed = (bi * 10_000 + pi) as u64;
            let vector = jittered(center, 0.15, seed);

            let embedding = EmbeddingEntity::new(
                ChunkId::from(chunk_id.clone()),
                DEFAULT_EMBEDDING_MODEL_NAME.to_string(),
                vector.len(),
            );
            use lattice_core::application::ports::EmbeddingRepositoryPort;
            emb_repo.save(&embedding, vector).await.unwrap();
        }
    }

    (db, doc_repo, emb_repo)
}

fn jittered(center: &[f32], jitter: f32, seed: u64) -> Vec<f32> {
    let mut out = Vec::with_capacity(center.len());
    let mut state = seed
        .wrapping_add(0x9E37_79B9_7F4A_7C15)
        .wrapping_mul(0xBF58_476D_1CE4_E5B9);
    for &c in center.iter() {
        state ^= state >> 30;
        state = state.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        state ^= state >> 27;
        state = state.wrapping_mul(0x94D0_49BB_1331_11EB);
        state ^= state >> 31;
        let unit = (state as u32 as f32) / (u32::MAX as f32);
        let n = (unit - 0.5) * 2.0 * jitter;
        out.push(c + n);
    }
    out
}

fn build_use_case(
    db: Database,
    doc_repo: Arc<MockDocumentRepository>,
    emb_repo: Arc<MockEmbeddingRepository>,
    llm: Arc<dyn LLMPort>,
) -> RunClusteringUseCase {
    let doc_port: Arc<dyn DocumentRepositoryPort> = doc_repo;
    let emb_port: Arc<dyn lattice_core::application::ports::EmbeddingRepositoryPort> = emb_repo;
    let cluster_repo: Arc<dyn ClusterRepositoryPort> = Arc::new(SqliteClusterRepository::new(db));
    let preview: Arc<dyn DocumentContentPreviewPort> = Arc::new(StubPreview);

    RunClusteringUseCase::new(doc_port, emb_port, cluster_repo, preview, Some(llm)).with_params(
        ClusteringParams {
            min_cluster_size: 5,
            min_samples: 3,
        },
    )
}

#[tokio::test]
async fn full_pipeline_finds_three_clusters_on_synthetic_vault() {
    let (db, doc_repo, emb_repo) = seed_three_blob_vault().await;
    let llm = CountingMockLlm::new();
    let counter = llm.counter();
    let llm_arc: Arc<dyn LLMPort> = Arc::new(llm);

    let use_case = build_use_case(db.clone(), doc_repo, emb_repo, llm_arc);
    let outcome = use_case.execute().await.unwrap();

    assert_eq!(
        outcome.clusters.len(),
        3,
        "expected 3 clusters, got {}",
        outcome.clusters.len()
    );
    // First run: every cluster needed an LLM call.
    assert_eq!(*counter.lock(), 3);
    // Each cluster got a real label from the mock LLM.
    for cluster in &outcome.clusters {
        assert!(!cluster.label.is_empty());
        assert_eq!(cluster.label_source, LabelSource::Llm);
    }
}

#[tokio::test]
async fn rerun_on_identical_input_triggers_zero_llm_calls() {
    let (db, doc_repo, emb_repo) = seed_three_blob_vault().await;

    let llm1 = Arc::new(CountingMockLlm::new());
    let counter1 = llm1.counter();
    let llm1_port: Arc<dyn LLMPort> = llm1;
    let uc1 = build_use_case(db.clone(), doc_repo.clone(), emb_repo.clone(), llm1_port);
    let first = uc1.execute().await.unwrap();
    assert_eq!(*counter1.lock(), first.clusters.len());

    // Same data, second pass → fingerprints should match exactly, no LLM calls.
    let llm2 = Arc::new(CountingMockLlm::new());
    let counter2 = llm2.counter();
    let llm2_port: Arc<dyn LLMPort> = llm2;
    let uc2 = build_use_case(db.clone(), doc_repo, emb_repo, llm2_port);
    let second = uc2.execute().await.unwrap();
    assert_eq!(
        *counter2.lock(),
        0,
        "re-running on identical data must not call the LLM again"
    );
    // Labels should be preserved exactly (inherited_exact path).
    assert_eq!(first.clusters.len(), second.clusters.len());
    for cluster in &second.clusters {
        assert_eq!(cluster.label_source, LabelSource::InheritedExact);
    }
}

#[tokio::test]
async fn sqlite_round_trip_preserves_clusters() {
    let (db, doc_repo, emb_repo) = seed_three_blob_vault().await;
    let llm = Arc::new(CountingMockLlm::new());
    let llm_port: Arc<dyn LLMPort> = llm;

    let uc = build_use_case(db.clone(), doc_repo, emb_repo, llm_port);
    let outcome = uc.execute().await.unwrap();

    let repo = SqliteClusterRepository::new(db);
    let latest = repo.get_latest_run().await.unwrap().unwrap();
    assert_eq!(latest.id, outcome.run.id);
    assert_eq!(latest.cluster_count, outcome.clusters.len() as i64);

    let (persisted, reads) =
        crate::tests::common::query_counts::count_reads(repo.get_clusters_for_run(&latest.id))
            .await;
    let persisted = persisted.unwrap();
    assert_eq!(reads, 2, "cluster count must not increase read queries");
    assert_eq!(persisted.len(), outcome.clusters.len());

    // Rebuild a mapping by fingerprint so we can cross-compare without relying on insertion order.
    let mut by_fp: std::collections::HashMap<String, _> = std::collections::HashMap::new();
    for c in persisted {
        by_fp.insert(c.fingerprint.clone(), c);
    }
    for original in &outcome.clusters {
        let reloaded = by_fp.get(&original.fingerprint).unwrap();
        assert_eq!(reloaded.label, original.label);
        assert_eq!(reloaded.description, original.description);
        assert_eq!(reloaded.member_doc_ids.len(), original.member_doc_ids.len());
        let mut expected_members = original.member_doc_ids.clone();
        expected_members.sort();
        assert_eq!(reloaded.member_doc_ids, expected_members);
        assert_eq!(reloaded.centroid.len(), original.centroid.len());
        assert_eq!(reloaded.label_source, original.label_source);
    }
}

#[tokio::test]
async fn vault_exceeding_core_sample_size_paginates_and_assigns_every_remaining_document() {
    use lattice_core::application::ports::EmbeddingRepositoryPort;

    let db = Database::new(fresh_sqlite_pool().await);
    let doc_repo = Arc::new(MockDocumentRepository::new());
    let emb_repo = Arc::new(MockEmbeddingRepository::new());

    // Three orthogonal directional clusters so cosine similarity cleanly
    // separates them.
    let centers = [
        vec![10.0_f32, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 0.0],
        vec![0.0_f32, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0],
        vec![0.0_f32, 0.0, 10.0, 0.0, 0.0, 0.0, 10.0, 0.0],
    ];
    let per_blob = 40; // 120 docs total, interleaved across paginated batches.

    for pi in 0..per_blob {
        for (bi, center) in centers.iter().enumerate() {
            let doc_id = format!("doc-{bi}-{pi}");
            let file_name = format!("file-{pi:04}-blob-{bi}.txt");
            doc_repo.add_document(make_document(&doc_id, &file_name));

            let chunk_id = format!("chunk-{doc_id}");
            emb_repo.register_chunk_document(&chunk_id, &doc_id);
            let vector = jittered(center, 0.15, (bi * 10_000 + pi) as u64);
            let embedding = EmbeddingEntity::new(
                ChunkId::from(chunk_id),
                DEFAULT_EMBEDDING_MODEL_NAME.to_string(),
                vector.len(),
            );
            emb_repo.save(&embedding, vector).await.unwrap();
        }
    }

    let llm: Arc<dyn LLMPort> = Arc::new(CountingMockLlm::new());
    // Core sample = 45 (15 per blob), remaining 75 documents fetched across
    // subsequent paginated `Page` batches and assigned by cosine similarity.
    let uc = build_use_case(db.clone(), doc_repo, emb_repo, llm).with_core_sample_size(45);
    let outcome = uc.execute().await.unwrap();

    assert_eq!(outcome.run.doc_count, 120);
    assert_eq!(outcome.clusters.len(), 3);

    let total_assigned: usize = outcome
        .clusters
        .iter()
        .map(|c| c.member_doc_ids.len())
        .sum::<usize>()
        + outcome.noise_doc_ids.len();
    assert_eq!(
        total_assigned, 120,
        "every document in the vault must be included"
    );

    for cluster in &outcome.clusters {
        assert_eq!(cluster.member_doc_ids.len(), 40);
        // Every member in a cluster belongs to the same synthetic blob prefix.
        let prefix = cluster.member_doc_ids[0]
            .split('-')
            .take(2)
            .collect::<Vec<_>>()
            .join("-");
        assert!(cluster
            .member_doc_ids
            .iter()
            .all(|id| id.starts_with(&format!("{prefix}-"))));
    }

    let persisted = SqliteClusterRepository::new(db)
        .get_clusters_for_run(&outcome.run.id)
        .await
        .unwrap();
    let persisted_total: usize = persisted.iter().map(|c| c.member_doc_ids.len()).sum();
    assert_eq!(persisted_total, 120);
}
