use crate::features::search::use_cases::hybrid_search::HybridSearchUseCase;
use async_trait::async_trait;
use lattice_core::application::contracts::search::{
    SearchModeDto, SearchRequestDto, SearchResultDto, SearchResultRecord,
};
use lattice_core::application::ports::{EmbeddingPort, TextSearchPort, VectorSearchPort};
use lattice_core::shared::error::Result;
use std::collections::HashSet;
use std::sync::Arc;

struct StubEmbedding;
#[async_trait]
impl EmbeddingPort for StubEmbedding {
    async fn embed_single(&self, _text: &str) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(vec![vec![1.0, 0.0]; texts.len()])
    }
    fn dimension(&self) -> usize {
        2
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
    fn model_identity(&self) -> String {
        "stub".to_owned()
    }
}

struct StubVector(Vec<SearchResultRecord>);
impl VectorSearchPort for StubVector {
    fn search(
        &self,
        _embedding: &[f32],
        limit: usize,
        threshold: f32,
    ) -> Result<Vec<SearchResultRecord>> {
        Ok(self
            .0
            .iter()
            .filter(|h| h.score >= threshold)
            .take(limit)
            .cloned()
            .collect())
    }
    fn search_scoped(
        &self,
        embedding: &[f32],
        top_k: usize,
        threshold: f32,
        allowed_document_ids: Option<&HashSet<String>>,
    ) -> Result<Vec<SearchResultRecord>> {
        let mut hits = self.search(embedding, usize::MAX, threshold)?;
        if let Some(allowed) = allowed_document_ids {
            hits.retain(|h| allowed.contains(&h.doc_id));
        }
        hits.truncate(top_k);
        Ok(hits)
    }
    fn search_excluded(
        &self,
        embedding: &[f32],
        top_k: usize,
        threshold: f32,
        excluded_document_ids: &HashSet<String>,
    ) -> Result<Vec<SearchResultRecord>> {
        let mut hits = self.search(embedding, usize::MAX, threshold)?;
        hits.retain(|h| !excluded_document_ids.contains(&h.doc_id));
        hits.truncate(top_k);
        Ok(hits)
    }
    fn add_embedding(&self, _id: String, _embedding: Vec<f32>) -> Result<()> {
        Ok(())
    }
    fn remove_embedding(&self, _id: &str) -> Result<()> {
        Ok(())
    }
    fn clear(&self) -> Result<()> {
        Ok(())
    }
    fn count(&self) -> usize {
        self.0.len()
    }
    fn dimension(&self) -> usize {
        2
    }
}

struct StubText(Vec<SearchResultRecord>);
#[async_trait]
impl TextSearchPort for StubText {
    async fn search(&self, _query: &str, top_k: usize) -> Result<Vec<SearchResultRecord>> {
        Ok(self.0.iter().take(top_k).cloned().collect())
    }
    async fn index_document(&self, _doc_id: &str, _content: &str) -> Result<()> {
        Ok(())
    }
    async fn index_batch(&self, _documents: &[(&str, &str)]) -> Result<()> {
        Ok(())
    }
    async fn remove_document(&self, _doc_id: &str) -> Result<()> {
        Ok(())
    }
    async fn clear(&self) -> Result<()> {
        Ok(())
    }
    async fn count(&self) -> Result<usize> {
        Ok(self.0.len())
    }
}

fn port_hit(chunk_id: &str, doc_id: &str, score: f32) -> SearchResultRecord {
    SearchResultRecord {
        chunk_id: chunk_id.into(),
        doc_id: doc_id.into(),
        score,
        content: format!("{chunk_id} text"),
    }
}

fn use_case(
    vector_hits: Vec<SearchResultRecord>,
    text_hits: Vec<SearchResultRecord>,
) -> HybridSearchUseCase {
    HybridSearchUseCase::new(
        Arc::new(StubEmbedding),
        Arc::new(StubVector(vector_hits)),
        Arc::new(StubText(text_hits)),
    )
}

fn ids(results: &[SearchResultDto]) -> Vec<&str> {
    results.iter().map(|r| r.id.as_str()).collect()
}

async fn attachment_fixture() -> Arc<dyn lattice_core::application::ports::ChunkRepositoryPort> {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect(":memory:")
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE documents (id TEXT PRIMARY KEY, owner_conversation_id TEXT);
         CREATE TABLE text_chunks (id TEXT PRIMARY KEY, document_id TEXT, content TEXT);
         INSERT INTO documents VALUES ('library', NULL), ('attached', 'some-chat');
         INSERT INTO text_chunks VALUES ('library-chunk', 'library', 'library text'),
                                        ('attached-chunk', 'attached', 'attached text');",
    )
    .execute(&pool)
    .await
    .unwrap();
    Arc::new(
        crate::infrastructure::persistence::repositories::ChunkRepository::new(
            lattice_core::shared::persistence::Database::new(pool),
        ),
    )
}

fn attachment_search(
    chunks: Arc<dyn lattice_core::application::ports::ChunkRepositoryPort>,
) -> HybridSearchUseCase {
    // The attachment is the nearer neighbour.
    use_case(
        vec![
            port_hit("attached-chunk", "attached", 0.95),
            port_hit("library-chunk", "library", 0.9),
        ],
        Vec::new(),
    )
    .with_chunk_repository(chunks)
}

fn vector(limit: usize) -> SearchRequestDto {
    SearchRequestDto {
        query: "anything".into(),
        limit: Some(limit),
        threshold: Some(0.5),
        mode: SearchModeDto::Vector,
    }
}

#[tokio::test]
async fn a_chat_attachment_does_not_take_a_vault_wide_vector_result_slot() {
    let search = attachment_search(attachment_fixture().await);

    let response = search.execute(vector(1)).await.unwrap();

    assert_eq!(ids(&response.results), ["library-chunk"]);
}

/// Chat's allow-list names its own attachments on purpose.
#[tokio::test]
async fn a_scoped_search_keeps_the_attachments_its_allow_list_names() {
    let search = attachment_search(attachment_fixture().await);
    let allowed = HashSet::from(["attached".to_owned(), "library".to_owned()]);

    let response = search
        .execute_scoped(vector(1), None, Some(&allowed))
        .await
        .unwrap();

    assert_eq!(ids(&response.results), ["attached-chunk"]);
}
