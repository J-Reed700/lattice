//! A memory saved on the Memory page is found by its meaning, not only by its
//! words.
use super::Container;
use crate::features::conversation::repository::ConversationRepository;
use crate::features::memory::commands::memory_create_impl;
use crate::features::memory::dto::MemoryCreateRequestDto;
use crate::infrastructure::persistence::database::{initialize_database, DatabaseConnection};
use lattice_core::application::ports::{EmbeddingPort, NoopHubSpokeTrigger};
use lattice_core::shared::error::Result;
use std::sync::Arc;
use std::time::Duration;

/// Finds every text about the same thing.
struct OneMeaning;

#[async_trait::async_trait]
impl EmbeddingPort for OneMeaning {
    async fn embed_single(&self, _: &str) -> Result<Vec<f32>> {
        Ok(vec![1.0, 0.0])
    }
    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        Ok(texts.iter().map(|_| vec![1.0, 0.0]).collect())
    }
    fn dimension(&self) -> usize {
        2
    }
    fn model_identity(&self) -> String {
        "one-meaning".into()
    }
    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

#[tokio::test]
async fn a_memory_saved_on_the_memory_page_is_found_by_meaning() -> anyhow::Result<()> {
    let data = tempfile::tempdir()?;
    let database = DatabaseConnection::new(data.path().join("app.db")).await?;
    initialize_database(database.database()).await?;
    let db = database.database().clone();
    let container = Container::new(
        db.clone(),
        None,
        "http://127.0.0.1:1",
        "test-model",
        data.path().to_path_buf(),
        Arc::default(),
    )
    .await?;
    let embedder: Arc<dyn EmbeddingPort> = Arc::new(OneMeaning);
    let loaded = Arc::clone(&embedder);
    container
        .embedding_runtime
        .get_or_load(|| async { Ok(loaded) })
        .await?;
    let mut tx = db.begin_write().await?;
    sqlx::query("INSERT INTO conversations (id, title) VALUES ('chat', 'chat')")
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let saved = memory_create_impl(
        &db,
        &NoopHubSpokeTrigger,
        MemoryCreateRequestDto {
            text: "Allergic to peanuts".into(),
            kind: "user_fact".into(),
            scope: "personal".into(),
            space_id: None,
            valid_from: None,
            valid_until: None,
        },
    )
    .await?;
    container.index_saved_memory(&saved.item_id).await;

    let chats = ConversationRepository::new(db).with_memory_embedding(Some(embedder));
    tokio::time::timeout(Duration::from_secs(30), async {
        while !chats
            .knowledge_semantic_scores("chat", "what can I cook tonight?")
            .await
            .contains_key(&saved.item_id)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await?;
    Ok(())
}
