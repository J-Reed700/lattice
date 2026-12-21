//! Integration tests for Memory Hub desktop adapters on migrated temp SQLite DBs.

use crate::features::hub::audit_log::BatchedAuditLog;
use crate::features::hub::memory_recall::HubMemoryRecall;
use crate::features::hub::repository::{grant_store, scope_sql};
use crate::features::hub::search_adapter::HubPassageSearch;
use crate::features::hub::source_reader::HubSourceReader;
use async_trait::async_trait;
use chrono::Utc;
use lattice_core::application::contracts::search::{
    BranchKind, QueryBranches, RankedBranch, RerankOptions, Reranked, SearchRequestDto,
    SearchResponseDto, SearchResultDto,
};
use lattice_core::application::ports::hybrid_search::{HybridSearchFactory, HybridSearchTrait};
use lattice_core::application::ports::vector_search_port::VectorIndexEntry;
use lattice_core::application::ports::{EmbeddingPort, TextSearchPort, VectorSearchPort};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use lattice_core::shared::testing::sqlite::migrated_in_memory;
use lattice_hub::domain::{
    AuditEntry, AuditOutcome, CapabilitySet, ClientId, Degradation, FactKind, FactScope, Grant,
    GrantableSensitivity, HubError, InstanceId, PassageId, PassageQuery, Principal, RecallQuery,
    Sensitivity, SourceRef, VaultId, VaultSelector,
};
use lattice_hub::policy::{Policy, Recall, Search};
use lattice_hub::ports::{AuditLog, GrantStore, MemoryRecall, PassageSearch, SourceReader};
use sqlx::{Row, SqlitePool};
use std::collections::HashSet;
use std::sync::Arc;

async fn db() -> (Database, SqlitePool) {
    let pool = migrated_in_memory().await.unwrap();
    (Database::new(pool.clone()), pool)
}

async fn insert_space(pool: &SqlitePool, id: &str, name: &str, sensitivity: &str) {
    sqlx::query(
        "INSERT INTO conversation_spaces (id, name, sensitivity, created_at, updated_at) \
         VALUES (?, ?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(id)
    .bind(name)
    .bind(sensitivity)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_doc_and_chunk(
    pool: &SqlitePool,
    doc_id: &str,
    chunk_id: &str,
    file_name: &str,
    content: &str,
    owner_conversation_id: Option<&str>,
) {
    sqlx::query(
        "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum, owner_conversation_id) \
         VALUES (?, ?, ?, 100, '2026-12-01T00:00:00Z', ?, ?)",
    )
    .bind(doc_id)
    .bind(format!("/vault/{file_name}"))
    .bind(file_name)
    .bind(format!("sum-{doc_id}"))
    .bind(owner_conversation_id)
    .execute(pool)
    .await
    .unwrap();

    sqlx::query(
        "INSERT INTO text_chunks (id, document_id, content, chunk_index) \
         VALUES (?, ?, ?, 0)",
    )
    .bind(chunk_id)
    .bind(doc_id)
    .bind(content)
    .execute(pool)
    .await
    .unwrap();
}

async fn link_doc_space(pool: &SqlitePool, doc_id: &str, space_id: &str) {
    sqlx::query("INSERT INTO document_space_memberships (document_id, space_id) VALUES (?, ?)")
        .bind(doc_id)
        .bind(space_id)
        .execute(pool)
        .await
        .unwrap();
}

async fn insert_conversation(pool: &SqlitePool, conv_id: &str, space_id: &str) {
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES (?, ?, ?, '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .bind(conv_id)
    .bind(conv_id)
    .bind(space_id)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_state (conversation_id, memory_revision, validity, schema_version) \
         VALUES (?, 0, 'ready', 1)",
    )
    .bind(conv_id)
    .execute(pool)
    .await
    .unwrap();
}

async fn insert_memory_item(
    pool: &SqlitePool,
    id: &str,
    conv_id: &str,
    kind: &str,
    label: &str,
    scope_kind: Option<&str>,
    scope_key: Option<&str>,
    created_at: &str,
) {
    sqlx::query(
        "INSERT INTO conversation_memory_items \
            (id, conversation_id, kind, state, label, created_at_sequence, changed_at_sequence, created_at, updated_at) \
         VALUES (?, ?, ?, 'active', ?, 1, 1, ?, ?)",
    )
    .bind(id)
    .bind(conv_id)
    .bind(kind)
    .bind(label)
    .bind(created_at)
    .bind(created_at)
    .execute(pool)
    .await
    .unwrap();

    if scope_kind.is_some() || scope_key.is_some() {
        sqlx::query(
            "INSERT INTO conversation_memory_attributes (item_id, scope_kind, scope_key, forgotten) \
             VALUES (?, ?, ?, 0)",
        )
        .bind(id)
        .bind(scope_kind)
        .bind(scope_key)
        .execute(pool)
        .await
        .unwrap();
    }
}

struct FailingEmbedder;

#[async_trait]
impl EmbeddingPort for FailingEmbedder {
    async fn embed_single(&self, _text: &str) -> Result<Vec<f32>> {
        Err(AppError::ServiceNotAvailable("no embedder".into()))
    }
    async fn embed_batch(&self, _texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Err(AppError::ServiceNotAvailable("no embedder".into()))
    }
    fn dimension(&self) -> usize {
        4
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(false)
    }
}

struct FixedEmbedder;

#[async_trait]
impl EmbeddingPort for FixedEmbedder {
    async fn embed_single(&self, _text: &str) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0, 0.0, 0.0])
    }
    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(vec![vec![1.0, 0.0, 0.0, 0.0]; texts.len()])
    }
    fn dimension(&self) -> usize {
        4
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

struct EmptyVectorIndex;

impl VectorSearchPort for EmptyVectorIndex {
    fn search(
        &self,
        _query_embedding: &[f32],
        _top_k: usize,
        _threshold: f32,
    ) -> Result<Vec<lattice_core::application::contracts::search::SearchResultRecord>> {
        Ok(Vec::new())
    }
    fn search_scoped(
        &self,
        _query_embedding: &[f32],
        _top_k: usize,
        _threshold: f32,
        _allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<Vec<lattice_core::application::contracts::search::SearchResultRecord>> {
        Ok(Vec::new())
    }
    fn search_excluded(
        &self,
        _query_embedding: &[f32],
        _top_k: usize,
        _threshold: f32,
        _excluded_document_ids: &HashSet<String>,
    ) -> Result<Vec<lattice_core::application::contracts::search::SearchResultRecord>> {
        Ok(Vec::new())
    }
    fn add_embedding(&self, _id: String, _embedding: Vec<f32>) -> Result<()> {
        Ok(())
    }
    fn publish_embeddings(&self, _entries: Vec<VectorIndexEntry>) -> Result<()> {
        Ok(())
    }
    fn remove_embedding(&self, _id: &str) -> Result<()> {
        Ok(())
    }
    fn clear(&self) -> Result<()> {
        Ok(())
    }
    fn count(&self) -> usize {
        0
    }
    fn dimension(&self) -> usize {
        4
    }
}

struct TestHybridFactory;

impl HybridSearchFactory for TestHybridFactory {
    fn hybrid(
        &self,
        embedder: Arc<dyn EmbeddingPort>,
        vectors: Arc<dyn VectorSearchPort>,
        text: Arc<dyn TextSearchPort>,
    ) -> Arc<dyn HybridSearchTrait> {
        Arc::new(TestHybrid {
            embedder,
            vectors,
            text,
        })
    }
}

struct TestHybrid {
    embedder: Arc<dyn EmbeddingPort>,
    vectors: Arc<dyn VectorSearchPort>,
    text: Arc<dyn TextSearchPort>,
}

#[async_trait]
impl HybridSearchTrait for TestHybrid {
    async fn execute_scoped(
        &self,
        _request: SearchRequestDto,
        _space_id: Option<&str>,
        _allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<SearchResponseDto> {
        Err(AppError::InternalError("unused".into()))
    }

    async fn search_branches(
        &self,
        query: &str,
        space_id: Option<&str>,
        allowed_document_ids: Option<&HashSet<String>>,
        limit: usize,
        vector_weight: f32,
        bm25_weight: f32,
    ) -> QueryBranches {
        let mut out = QueryBranches::default();
        if let Ok(embedding) = self.embedder.embed_query(query).await {
            if let Ok(hits) =
                self.vectors
                    .search_scoped(&embedding, limit, 0.0, allowed_document_ids)
            {
                out.answered += 1;
                out.branches.push(RankedBranch {
                    kind: BranchKind::Vector,
                    weight: vector_weight,
                    score_floor: 0.0,
                    results: hits
                        .into_iter()
                        .map(|hit| SearchResultDto {
                            id: hit.chunk_id,
                            title: String::new(),
                            content: hit.content,
                            score: hit.score,
                            path: None,
                            document_id: Some(hit.doc_id),
                            position: None,
                            vector_score: None,
                            bm25_score: None,
                            vector_rank: None,
                            bm25_rank: None,
                            metadata: Default::default(),
                        })
                        .collect(),
                });
            }
        }
        if let Ok(hits) = self
            .text
            .search_scoped(query, limit, space_id, allowed_document_ids)
            .await
        {
            out.answered += 1;
            out.branches.push(RankedBranch {
                kind: BranchKind::Lexical,
                weight: bm25_weight,
                score_floor: 0.0,
                results: hits
                    .into_iter()
                    .map(|hit| SearchResultDto {
                        id: hit.chunk_id,
                        title: String::new(),
                        content: hit.content,
                        score: hit.score,
                        path: None,
                        document_id: Some(hit.doc_id),
                        position: None,
                        vector_score: None,
                        bm25_score: None,
                        vector_rank: None,
                        bm25_rank: None,
                        metadata: Default::default(),
                    })
                    .collect(),
            });
        }
        out
    }

    fn fuse(&self, branches: Vec<RankedBranch>, limit: usize) -> Vec<SearchResultDto> {
        branches
            .into_iter()
            .flat_map(|b| b.results)
            .take(limit)
            .collect()
    }

    async fn rerank(&self, response: SearchResponseDto, _options: &RerankOptions) -> Reranked {
        Reranked {
            response,
            applied: false,
        }
    }
}

fn search_scope(
    vaults: VaultSelector,
    ceiling: GrantableSensitivity,
) -> lattice_hub::policy::EffectiveScope {
    let grant = Grant::builder()
        .read_vaults(vaults.clone())
        .read_ceiling(Some(ceiling))
        .capabilities(CapabilitySet::read_only())
        .build()
        .unwrap();
    let principal = Principal::from_authenticated(lattice_hub::generate_client_id(), grant);
    Policy::new()
        .permit::<Search>(&principal, &vaults)
        .unwrap()
        .scope()
        .clone()
}

fn recall_scope(
    vaults: VaultSelector,
    ceiling: GrantableSensitivity,
    include_personal_memory: bool,
) -> lattice_hub::policy::EffectiveScope {
    let grant = Grant::builder()
        .read_vaults(vaults.clone())
        .read_ceiling(Some(ceiling))
        .include_personal_memory(include_personal_memory)
        .capabilities(CapabilitySet::read_only())
        .build()
        .unwrap();
    let principal = Principal::from_authenticated(lattice_hub::generate_client_id(), grant);
    Policy::new()
        .permit::<Recall>(&principal, &vaults)
        .unwrap()
        .scope()
        .clone()
}

#[tokio::test]
async fn multi_space_max_sensitivity_dominance_and_chat_attachments_never_leak() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_personal", "Personal", "personal").await;
    insert_space(&pool, "sp_sensitive", "Sensitive", "sensitive").await;
    insert_space(&pool, "sp_restricted", "Restricted", "restricted").await;

    // Sole exact keyword match lives in BOTH personal and restricted spaces.
    insert_doc_and_chunk(
        &pool,
        "doc_mixed_restricted",
        "chk_mixed_restricted",
        "mixed.md",
        "zephyrmarker classified secret",
        None,
    )
    .await;
    link_doc_space(&pool, "doc_mixed_restricted", "sp_personal").await;
    link_doc_space(&pool, "doc_mixed_restricted", "sp_restricted").await;

    // Chat attachment must never leak even though it also matches the keyword.
    insert_doc_and_chunk(
        &pool,
        "doc_attachment",
        "chk_attachment",
        "attachment.md",
        "zephyrmarker private attachment",
        Some("conv_1"),
    )
    .await;

    let adapter = HubPassageSearch::new(
        database.clone(),
        Arc::new(EmptyVectorIndex),
        Arc::new(FixedEmbedder),
        Arc::new(TestHybridFactory),
        Sensitivity::Personal,
        InstanceId::new("hub-1").unwrap(),
    );

    let query = PassageQuery::new("zephyrmarker", VaultSelector::All);
    for ceiling in [
        GrantableSensitivity::PERSONAL,
        GrantableSensitivity::SENSITIVE,
    ] {
        let scope = search_scope(VaultSelector::All, ceiling);
        let page = adapter.search(&query, &scope).await.unwrap();
        assert!(
            page.items.is_empty(),
            "ceiling {ceiling} leaked {:?}",
            page.items
        );
    }

    // Even querying only the granted personal vault must still exclude the doc
    // that also sits in restricted.
    let personal_only = VaultSelector::only([VaultId::new("sp_personal").unwrap()]);
    let scope = search_scope(personal_only.clone(), GrantableSensitivity::SENSITIVE);
    let page = adapter
        .search(&PassageQuery::new("zephyrmarker", personal_only), &scope)
        .await
        .unwrap();
    assert!(page.items.is_empty());

    // Deny-set used by the vector branch must include both restricted and attachment.
    let denied = scope_sql::load_denied_document_ids(
        &database,
        GrantableSensitivity::SENSITIVE,
        Sensitivity::Personal,
    )
    .await
    .unwrap();
    assert!(denied.contains("doc_mixed_restricted"));
    assert!(denied.contains("doc_attachment"));
}

#[tokio::test]
async fn unfiled_documents_respect_default_vault_sensitivity() {
    let (database, pool) = db().await;
    insert_doc_and_chunk(
        &pool,
        "doc_unfiled",
        "chk_unfiled",
        "unfiled.md",
        "unfiledtokencontent",
        None,
    )
    .await;

    let sensitive_default = HubPassageSearch::new(
        database.clone(),
        Arc::new(EmptyVectorIndex),
        Arc::new(FixedEmbedder),
        Arc::new(TestHybridFactory),
        Sensitivity::Sensitive,
        InstanceId::new("hub-1").unwrap(),
    );

    let query = PassageQuery::new("unfiledtokencontent", VaultSelector::All);
    let personal_scope = search_scope(VaultSelector::All, GrantableSensitivity::PERSONAL);
    let sensitive_scope = search_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE);

    assert!(sensitive_default
        .search(&query, &personal_scope)
        .await
        .unwrap()
        .items
        .is_empty());
    assert_eq!(
        sensitive_default
            .search(&query, &sensitive_scope)
            .await
            .unwrap()
            .items
            .len(),
        1
    );
}

#[tokio::test]
async fn passage_vaults_expose_only_granted_vault_ids() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_granted", "Granted", "personal").await;
    insert_space(&pool, "sp_other", "Other", "sensitive").await;
    insert_doc_and_chunk(
        &pool,
        "doc_shared",
        "chk_shared",
        "shared.md",
        "sharedvaulttoken",
        None,
    )
    .await;
    link_doc_space(&pool, "doc_shared", "sp_granted").await;
    link_doc_space(&pool, "doc_shared", "sp_other").await;

    let adapter = HubPassageSearch::new(
        database,
        Arc::new(EmptyVectorIndex),
        Arc::new(FixedEmbedder),
        Arc::new(TestHybridFactory),
        Sensitivity::Personal,
        InstanceId::new("hub-1").unwrap(),
    );

    let granted_only = VaultSelector::only([VaultId::new("sp_granted").unwrap()]);
    let scope = search_scope(granted_only.clone(), GrantableSensitivity::SENSITIVE);
    let page = adapter
        .search(&PassageQuery::new("sharedvaulttoken", granted_only), &scope)
        .await
        .unwrap();
    assert_eq!(page.items.len(), 1);
    assert_eq!(
        page.items[0].vaults,
        vec![VaultId::new("sp_granted").unwrap()]
    );
}

#[tokio::test]
async fn read_out_of_scope_returns_not_found_for_passage_and_document() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_restricted", "Restricted", "restricted").await;
    insert_doc_and_chunk(
        &pool,
        "doc_secret",
        "chk_secret",
        "secret.md",
        "top secret body",
        None,
    )
    .await;
    link_doc_space(&pool, "doc_secret", "sp_restricted").await;

    let reader = HubSourceReader::new(
        database,
        Sensitivity::Personal,
        InstanceId::new("hub-1").unwrap(),
    );
    let scope = search_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE);

    let by_passage = reader
        .read(
            &SourceRef::Passage(PassageId::new("chk_secret").unwrap()),
            None,
            &scope,
        )
        .await;
    assert!(matches!(by_passage, Err(HubError::NotFound)));

    let by_doc = reader
        .read(
            &SourceRef::Document {
                id: "doc_secret".to_owned(),
            },
            None,
            &scope,
        )
        .await;
    assert!(matches!(by_doc, Err(HubError::NotFound)));
}

#[tokio::test]
async fn vector_branch_failure_surfaces_embeddings_unavailable_with_lexical_results() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_ok", "OK", "personal").await;
    insert_doc_and_chunk(
        &pool,
        "doc_ok",
        "chk_ok",
        "ok.md",
        "degradedmodetoken works over lexical",
        None,
    )
    .await;
    link_doc_space(&pool, "doc_ok", "sp_ok").await;

    let adapter = HubPassageSearch::new(
        database,
        Arc::new(EmptyVectorIndex),
        Arc::new(FailingEmbedder),
        Arc::new(TestHybridFactory),
        Sensitivity::Personal,
        InstanceId::new("hub-1").unwrap(),
    );

    let scope = search_scope(VaultSelector::All, GrantableSensitivity::PERSONAL);
    let page = adapter
        .search(
            &PassageQuery::new("degradedmodetoken", VaultSelector::All),
            &scope,
        )
        .await
        .unwrap();

    assert_eq!(page.degraded, Some(Degradation::EmbeddingsUnavailable));
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].id.as_str(), "chk_ok");
}

#[tokio::test]
async fn memory_recall_enforces_scope_kinds_and_deterministic_keyset_pagination() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_personal", "Personal", "personal").await;
    insert_space(&pool, "sp_restricted", "Restricted", "restricted").await;
    insert_conversation(&pool, "conv_personal", "sp_personal").await;
    insert_conversation(&pool, "conv_restricted", "sp_restricted").await;

    // Visible space-scoped fact
    insert_memory_item(
        &pool,
        "m1",
        "conv_personal",
        "decision",
        "use sqlite",
        Some("space"),
        Some("sp_personal"),
        "2026-12-01T00:00:00Z",
    )
    .await;
    // Visible NULL-scope shared-kind fact inheriting conv_personal's space (same timestamp tie-break on id!)
    insert_memory_item(
        &pool,
        "m2",
        "conv_personal",
        "preference",
        "keep local",
        None,
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;
    // Personal fact from personal space
    insert_memory_item(
        &pool,
        "m3",
        "conv_personal",
        "user_fact",
        "prefers rust",
        Some("personal"),
        None,
        "2026-12-02T00:00:00Z",
    )
    .await;
    // Personal fact originating in a restricted space MUST be excluded
    insert_memory_item(
        &pool,
        "m_restricted_personal",
        "conv_restricted",
        "user_fact",
        "restricted secret",
        Some("personal"),
        None,
        "2026-12-02T00:00:00Z",
    )
    .await;
    // Excluded scopes (use valid ledger `kind` = 'user_fact' while varying `scope_kind`).
    for (id, scope_kind, key) in [
        ("m_conv", "conversation", None),
        ("m_folder", "folder", Some("folder_1")),
        ("m_course", "course", Some("course_1")),
    ] {
        insert_memory_item(
            &pool,
            id,
            "conv_personal",
            "user_fact",
            "excluded",
            Some(scope_kind),
            key,
            "2026-12-03T00:00:00Z",
        )
        .await;
    }

    let recall = HubMemoryRecall::new(database, InstanceId::new("hub-1").unwrap());

    // With include_personal_memory = true, page size 2 paginates m1, m2 -> m3.
    let scope_with_personal =
        recall_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE, true);
    let page1 = recall
        .recall(
            &RecallQuery::new(VaultSelector::All).with_limit(2),
            &scope_with_personal,
        )
        .await
        .unwrap();
    let ids1: Vec<&str> = page1.items.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids1, vec!["m1", "m2"]);
    assert_eq!(
        page1.items[0].scope,
        FactScope::Space(VaultId::new("sp_personal").unwrap())
    );
    let cursor = page1.next.expect("expected continuation cursor");

    let page2 = recall
        .recall(
            &RecallQuery::new(VaultSelector::All)
                .with_limit(2)
                .with_cursor(cursor),
            &scope_with_personal,
        )
        .await
        .unwrap();
    let ids2: Vec<&str> = page2.items.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids2, vec!["m3"]);
    assert_eq!(page2.items[0].scope, FactScope::Personal);
    assert_eq!(page2.items[0].kind, FactKind::UserFact);
    assert!(page2.next.is_none());

    // With include_personal_memory = false, only m1 and m2 are visible.
    let scope_no_personal =
        recall_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE, false);
    let without_personal = recall
        .recall(
            &RecallQuery::new(VaultSelector::All).with_limit(10),
            &scope_no_personal,
        )
        .await
        .unwrap();
    let ids_np: Vec<&str> = without_personal
        .items
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    assert_eq!(ids_np, vec!["m1", "m2"]);
}

#[tokio::test]
async fn null_scope_memories_match_space_pool_sharing_rules() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_personal", "Personal", "personal").await;
    insert_conversation(&pool, "conv_space", "sp_personal").await;
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, explorer_root, created_at, updated_at) \
         VALUES ('conv_folder', 'Folder Chat', 'sp_personal', '/tmp/repo', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO learning_programs \
            (id, title, goal, status, revision, prior_knowledge, minutes_per_session, model_name, created_at) \
         VALUES ('prog_1', 'Course', 'Learn', 'active', 0, '', 20, 'm', 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, program_id, created_at, updated_at) \
         VALUES ('conv_course', 'Course Chat', 'sp_personal', 'prog_1', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO git_reviews (id, root, title, comparison_json, created_at, updated_at) \
         VALUES ('rev_1', NULL, 'Review', '{}', 0, 0)",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, review_id, created_at, updated_at) \
         VALUES ('conv_review', 'Review Chat', 'sp_personal', 'rev_1', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    for conv_id in ["conv_folder", "conv_course", "conv_review"] {
        sqlx::query(
            "INSERT INTO conversation_memory_state (conversation_id, memory_revision, validity, schema_version) \
             VALUES (?, 0, 'ready', 1)",
        )
        .bind(conv_id)
        .execute(&pool)
        .await
        .unwrap();
    }

    // Shared kinds in an ordinary space chat MUST be visible.
    for (id, kind) in [
        ("ok_user_fact", "user_fact"),
        ("ok_preference", "preference"),
        ("ok_goal", "goal"),
    ] {
        insert_memory_item(
            &pool,
            id,
            "conv_space",
            kind,
            "shared",
            None,
            None,
            "2026-12-01T00:00:00Z",
        )
        .await;
    }
    // Non-shared kinds with NULL scope MUST NOT leak even in an ordinary space chat.
    let mut blocked_ids = Vec::new();
    for (id, kind) in [
        ("blk_decision", "decision"),
        ("blk_constraint", "constraint"),
        ("blk_open_q", "open_question"),
    ] {
        insert_memory_item(
            &pool,
            id,
            "conv_space",
            kind,
            "private kind",
            None,
            None,
            "2026-12-02T00:00:00Z",
        )
        .await;
        blocked_ids.push(id);
    }
    // Shared-kind user_fact with NULL scope in folder/course/review chats MUST NOT leak.
    for (id, conv) in [
        ("blk_folder", "conv_folder"),
        ("blk_course", "conv_course"),
        ("blk_review", "conv_review"),
    ] {
        insert_memory_item(
            &pool,
            id,
            conv,
            "user_fact",
            "private pool",
            None,
            None,
            "2026-12-03T00:00:00Z",
        )
        .await;
        blocked_ids.push(id);
    }

    let recall = HubMemoryRecall::new(database, InstanceId::new("hub-1").unwrap());
    let scope = recall_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE, true);
    let page = recall
        .recall(&RecallQuery::new(VaultSelector::All).with_limit(50), &scope)
        .await
        .unwrap();
    let visible_ids: Vec<&str> = page.items.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        visible_ids,
        vec!["ok_goal", "ok_preference", "ok_user_fact"]
    );

    for id in blocked_ids {
        let mid = lattice_hub::domain::MemoryId::new(id).unwrap();
        assert!(
            recall.get_by_id(&mid, &scope).await.unwrap().is_none(),
            "NULL-scoped memory {id} must not be readable via get_by_id"
        );
    }
}

#[tokio::test]
async fn rebuild_required_conversations_excluded_from_hub_recall_and_sync() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_personal", "Personal", "personal").await;
    insert_conversation(&pool, "conv_ready", "sp_personal").await;
    sqlx::query(
        "INSERT INTO conversations (id, title, space_id, created_at, updated_at) \
         VALUES ('conv_stale', 'Stale', 'sp_personal', '2026-12-01T00:00:00Z', '2026-12-01T00:00:00Z')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO conversation_memory_state (conversation_id, memory_revision, validity, schema_version) \
         VALUES ('conv_stale', 0, 'rebuild_required', 1)",
    )
    .execute(&pool)
    .await
    .unwrap();

    insert_memory_item(
        &pool,
        "mem_ready",
        "conv_ready",
        "user_fact",
        "ready fact",
        Some("space"),
        Some("sp_personal"),
        "2026-12-01T00:00:00Z",
    )
    .await;
    insert_memory_item(
        &pool,
        "mem_stale",
        "conv_stale",
        "user_fact",
        "stale fact",
        Some("space"),
        Some("sp_personal"),
        "2026-12-01T00:00:00Z",
    )
    .await;

    let recall = HubMemoryRecall::new(database.clone(), InstanceId::new("hub-1").unwrap());
    let scope = recall_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE, true);
    let page = recall
        .recall(&RecallQuery::new(VaultSelector::All), &scope)
        .await
        .unwrap();
    assert_eq!(
        page.items.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["mem_ready"]
    );
    assert!(recall
        .get_by_id(
            &lattice_hub::domain::MemoryId::new("mem_stale").unwrap(),
            &scope
        )
        .await
        .unwrap()
        .is_none());

    let caller = ClientId::new("sync-test-caller").unwrap();
    let sync_feed = crate::features::hub::memory_sync_feed::SqlMemorySyncFeed::new(database);
    let sync_page = lattice_hub::ports::MemorySyncFeed::list_memory_sync(
        &sync_feed,
        &lattice_hub::domain::MemorySyncQuery::new(VaultSelector::All),
        &scope,
        &caller,
    )
    .await
    .unwrap();
    assert_eq!(
        sync_page
            .items
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>(),
        vec!["mem_ready"]
    );
}

#[tokio::test]
async fn domain_sql_scope_equivalence_matrix() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_pub", "Public", "public").await;
    insert_space(&pool, "sp_per", "Personal", "personal").await;
    insert_space(&pool, "sp_sen", "Sensitive", "sensitive").await;
    insert_space(&pool, "sp_res", "Restricted", "restricted").await;

    // Documents spanning every sensitivity level + multi-space dominance + unfiled + attachment.
    for (doc_id, chk_id, spaces, owner) in [
        ("d_pub", "c_pub", vec!["sp_pub"], None),
        ("d_per", "c_per", vec!["sp_per"], None),
        ("d_sen", "c_sen", vec!["sp_sen"], None),
        ("d_res", "c_res", vec!["sp_res"], None),
        ("d_pub_sen", "c_pub_sen", vec!["sp_pub", "sp_sen"], None),
        ("d_pub_res", "c_pub_res", vec!["sp_pub", "sp_res"], None),
        ("d_unfiled", "c_unfiled", vec![], None),
        ("d_attach", "c_attach", vec!["sp_pub"], Some("conv_priv")),
    ] {
        insert_doc_and_chunk(
            &pool,
            doc_id,
            chk_id,
            &format!("{doc_id}.md"),
            "equivtoken",
            owner,
        )
        .await;
        for sp in spaces {
            link_doc_space(&pool, doc_id, sp).await;
        }
    }

    let reader = HubSourceReader::new(
        database.clone(),
        Sensitivity::Personal,
        InstanceId::new("hub-eq").unwrap(),
    );

    // Every (vault_grant, ceiling, expected_visible_docs) must match exact
    // EffectiveScope dominance rules.
    let cases: &[(VaultSelector, GrantableSensitivity, &[&str])] = &[
        (VaultSelector::All, GrantableSensitivity::PUBLIC, &["d_pub"]),
        (
            VaultSelector::All,
            GrantableSensitivity::PERSONAL,
            &["d_pub", "d_per", "d_unfiled"],
        ),
        (
            VaultSelector::All,
            GrantableSensitivity::SENSITIVE,
            &["d_pub", "d_per", "d_sen", "d_pub_sen", "d_unfiled"],
        ),
        (
            VaultSelector::only([VaultId::new("sp_pub").unwrap()]),
            GrantableSensitivity::SENSITIVE,
            &["d_pub", "d_pub_sen"],
        ),
        (
            VaultSelector::only([
                VaultId::new("sp_pub").unwrap(),
                VaultId::new("sp_sen").unwrap(),
            ]),
            GrantableSensitivity::PERSONAL,
            &["d_pub"],
        ),
    ];

    let all_docs = [
        "d_pub",
        "d_per",
        "d_sen",
        "d_res",
        "d_pub_sen",
        "d_pub_res",
        "d_unfiled",
        "d_attach",
    ];
    for (vaults, ceiling, expected) in cases {
        let scope = search_scope(vaults.clone(), *ceiling);
        for doc_id in all_docs {
            let readable = reader
                .read(
                    &SourceRef::Document {
                        id: doc_id.to_owned(),
                    },
                    None,
                    &scope,
                )
                .await
                .is_ok();
            let should_read = expected.contains(&doc_id);
            assert_eq!(
                readable, should_read,
                "mismatch for doc={doc_id}, vaults={vaults:?}, ceiling={ceiling:?}"
            );
        }
    }

    // Memory temporal validity & scope equivalence.
    insert_conversation(&pool, "conv_eq_pub", "sp_pub").await;
    insert_conversation(&pool, "conv_eq_res", "sp_res").await;
    insert_memory_item(
        &pool,
        "meq_active",
        "conv_eq_pub",
        "user_fact",
        "active",
        Some("space"),
        Some("sp_pub"),
        "2026-12-01T00:00:00Z",
    )
    .await;
    insert_memory_item(
        &pool,
        "meq_future",
        "conv_eq_pub",
        "user_fact",
        "future",
        Some("space"),
        Some("sp_pub"),
        "2026-12-01T00:00:00Z",
    )
    .await;
    sqlx::query("UPDATE conversation_memory_attributes SET valid_from = '2099-01-01T00:00:00Z' WHERE item_id = 'meq_future'")
        .execute(&pool)
        .await
        .unwrap();
    insert_memory_item(
        &pool,
        "meq_expired",
        "conv_eq_pub",
        "user_fact",
        "expired",
        Some("space"),
        Some("sp_pub"),
        "2026-12-01T00:00:00Z",
    )
    .await;
    sqlx::query("UPDATE conversation_memory_attributes SET valid_until = '2020-01-01T00:00:00Z' WHERE item_id = 'meq_expired'")
        .execute(&pool)
        .await
        .unwrap();
    insert_memory_item(
        &pool,
        "meq_res_pers",
        "conv_eq_res",
        "user_fact",
        "restricted personal",
        Some("personal"),
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;

    let recall = HubMemoryRecall::new(database, InstanceId::new("hub-eq").unwrap());
    let pub_scope = recall_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE, true);
    let page = recall
        .recall(&RecallQuery::new(VaultSelector::All), &pub_scope)
        .await
        .unwrap();
    assert_eq!(
        page.items.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        vec!["meq_active"]
    );
}

#[tokio::test]
async fn memory_sync_tombstones_never_leak_private_or_unauthorized_personal_items() {
    let (database, pool) = db().await;
    insert_space(&pool, "sp_work", "Work", "personal").await;
    insert_conversation(&pool, "conv_work", "sp_work").await;
    insert_conversation(&pool, "hub_inbox:space_general", "space_general").await;
    // (a) Private conversation-scoped user_fact in a space chat: forgotten AND resolved.
    insert_memory_item(
        &pool,
        "priv_forgotten",
        "conv_work",
        "user_fact",
        "private forgotten secret",
        Some("conversation"),
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;
    insert_memory_item(
        &pool,
        "priv_resolved",
        "conv_work",
        "user_fact",
        "private resolved secret",
        Some("conversation"),
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;
    // (b) Personal memory in hub_inbox:space_general that will be forgotten.
    insert_memory_item(
        &pool,
        "pers_forgotten",
        "hub_inbox:space_general",
        "preference",
        "personal forgotten fact",
        Some("personal"),
        None,
        "2026-12-01T00:00:00Z",
    )
    .await;
    // (c) Space-scoped memory in sp_work that will be forgotten.
    insert_memory_item(
        &pool,
        "space_forgotten",
        "conv_work",
        "decision",
        "space forgotten decision",
        Some("space"),
        Some("sp_work"),
        "2026-12-01T00:00:00Z",
    )
    .await;

    let mut tx = database.begin_write().await.unwrap();
    crate::infrastructure::persistence::memory_ledger::forget_memory_tx(
        &mut tx,
        "priv_forgotten",
        &["conv_work"],
        "2026-12-02T00:00:00Z",
        "user_forget",
        None,
    )
    .await
    .unwrap();
    crate::infrastructure::persistence::memory_ledger::forget_memory_tx(
        &mut tx,
        "pers_forgotten",
        &["hub_inbox:space_general"],
        "2026-12-02T00:00:00Z",
        "user_forget",
        None,
    )
    .await
    .unwrap();
    crate::infrastructure::persistence::memory_ledger::forget_memory_tx(
        &mut tx,
        "space_forgotten",
        &["conv_work"],
        "2026-12-02T00:00:00Z",
        "user_forget",
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    sqlx::query(
        "UPDATE conversation_memory_items SET state = 'resolved' WHERE id = 'priv_resolved'",
    )
    .execute(&pool)
    .await
    .unwrap();

    let caller = ClientId::new("tomb-test-caller").unwrap();
    let feed = crate::features::hub::memory_sync_feed::SqlMemorySyncFeed::new(database);
    let query = lattice_hub::domain::MemorySyncQuery::new(VaultSelector::All);

    // Only({"space_general"}) with include_personal_memory = false must see NEITHER private NOR personal tombstones.
    let scope_gen_no_pers = recall_scope(
        VaultSelector::only([VaultId::new("space_general").unwrap()]),
        GrantableSensitivity::SENSITIVE,
        false,
    );
    let gen_page = lattice_hub::ports::MemorySyncFeed::list_memory_sync(
        &feed,
        &query,
        &scope_gen_no_pers,
        &caller,
    )
    .await
    .unwrap();
    assert!(
        gen_page.items.is_empty(),
        "unexpected leak for Only(space_general) without personal: {:?}",
        gen_page.items
    );

    // Only({"sp_work"}) with include_personal_memory = false must see ONLY `space_forgotten` with FactScope::Space("sp_work").
    let scope_work = recall_scope(
        VaultSelector::only([VaultId::new("sp_work").unwrap()]),
        GrantableSensitivity::SENSITIVE,
        false,
    );
    let work_page =
        lattice_hub::ports::MemorySyncFeed::list_memory_sync(&feed, &query, &scope_work, &caller)
            .await
            .unwrap();
    assert_eq!(work_page.items.len(), 1);
    assert_eq!(work_page.items[0].id.as_str(), "space_forgotten");
    assert_eq!(
        work_page.items[0].status,
        lattice_hub::domain::MemorySyncStatus::Forgotten
    );
    assert_eq!(
        work_page.items[0].scope,
        FactScope::Space(VaultId::new("sp_work").unwrap())
    );

    // All with include_personal_memory = true sees both `pers_forgotten` and `space_forgotten`, NEVER private items.
    let scope_all_pers = recall_scope(VaultSelector::All, GrantableSensitivity::SENSITIVE, true);
    let all_page = lattice_hub::ports::MemorySyncFeed::list_memory_sync(
        &feed,
        &query,
        &scope_all_pers,
        &caller,
    )
    .await
    .unwrap();
    let mut ids: Vec<&str> = all_page.items.iter().map(|m| m.id.as_str()).collect();
    ids.sort();
    assert_eq!(ids, vec!["pers_forgotten", "space_forgotten"]);
    let pers_entry = all_page
        .items
        .iter()
        .find(|m| m.id.as_str() == "pers_forgotten")
        .unwrap();
    assert_eq!(pers_entry.scope, FactScope::Personal);
    assert_eq!(
        pers_entry.status,
        lattice_hub::domain::MemorySyncStatus::Forgotten
    );
}

#[tokio::test]
async fn grant_store_revocation_takes_effect_immediately() {
    let (database, _pool) = db().await;
    let store = grant_store::SqlGrantStore::new(database.clone());
    let created = grant_store::create_client(&database, "claude-code", &Grant::owner_default())
        .await
        .unwrap();
    let debug = format!("{created:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(&created.token));
    let digest = grant_store::hash_bearer_token(&created.token);

    let resolved = store.by_token(&digest).await.unwrap();
    assert!(resolved.is_some());
    assert_eq!(resolved.unwrap().0, created.id);

    assert!(grant_store::revoke_client(&database, created.id.as_str())
        .await
        .unwrap());
    assert!(store.by_token(&digest).await.unwrap().is_none());

    let unknown = grant_store::hash_bearer_token("nonexistent");
    assert!(store.by_token(&unknown).await.unwrap().is_none());
}

#[tokio::test]
async fn batched_audit_log_flushes_metadata_only_on_shutdown() {
    let (database, pool) = db().await;
    let audit = BatchedAuditLog::start(database);

    audit
        .record(AuditEntry {
            at: Utc::now(),
            client_id: ClientId::new("cli-1").unwrap(),
            operation: "search".to_owned(),
            outcome: AuditOutcome::Ok,
            result_ids: vec!["chk_1".to_owned(), "chk_2".to_owned()],
            latency_ms: 17,
        })
        .await;
    audit.shutdown().await;

    let rows = sqlx::query(
        "SELECT client_id, operation, outcome, result_ids_json, latency_ms FROM hub_audit",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].get::<String, _>("client_id"), "cli-1");
    assert_eq!(rows[0].get::<String, _>("operation"), "search");
    assert_eq!(rows[0].get::<String, _>("outcome"), "ok");
    assert_eq!(
        rows[0].get::<String, _>("result_ids_json"),
        "[\"chk_1\",\"chk_2\"]"
    );
    assert_eq!(rows[0].get::<i64, _>("latency_ms"), 17);
}
