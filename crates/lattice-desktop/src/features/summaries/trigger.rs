//! Durable coalesced summary admission: one worker, one active generation,
//! and no task/body allocated per indexing notification.
use crate::features::summaries::use_cases::GenerateDocumentSummariesUseCase;
use async_trait::async_trait;
use lattice_core::application::ports::DocumentIndexObserver;
use lattice_core::shared::persistence::Database;
use lattice_core::shared::runtime::background::BackgroundTasks;
use parking_lot::Mutex as SyncMutex;
use std::path::Path;
use std::sync::Arc;
use tokio::sync::{Mutex as AsyncMutex, Notify};
use tokio_util::sync::CancellationToken;

struct Hook {
    use_case: Arc<GenerateDocumentSummariesUseCase>,
    database: Database,
    wake: Notify,
    cancel: CancellationToken,
    operation: AsyncMutex<()>,
    /// Stops the run in progress, or the next one when none is. A delete
    /// cancels it; the worker replaces it after each run.
    generation_cancel: SyncMutex<CancellationToken>,
}

/// Where indexing reports to the summary tier: the post-index hook the tier's
/// registration installs, or nothing while the tier is off. The container
/// owns one and hands it to every indexer as its [`DocumentIndexObserver`].
#[derive(Default)]
pub struct SummaryTrigger {
    hook: SyncMutex<Option<Arc<Hook>>>,
}

impl SummaryTrigger {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register_post_index_hook(
        &self,
        use_case: Arc<GenerateDocumentSummariesUseCase>,
        database: Database,
        background: &BackgroundTasks,
    ) {
        self.clear_post_index_hook();
        let cancel = background.token().child_token();
        let hook = Arc::new(Hook {
            use_case,
            database,
            wake: Notify::new(),
            cancel: cancel.clone(),
            operation: AsyncMutex::new(()),
            generation_cancel: SyncMutex::new(cancel.child_token()),
        });
        *self.hook.lock() = Some(hook.clone());
        background.spawn(run(hook));
    }

    pub fn clear_post_index_hook(&self) {
        if let Some(hook) = self.hook.lock().take() {
            hook.cancel.cancel();
        }
    }

    fn hook(&self) -> Option<Arc<Hook>> {
        self.hook.lock().clone()
    }

    pub async fn notify_document_indexed(&self, document_id: &str) {
        let Some(hook) = self
            .hook()
            .filter(|h| h.use_case.is_enabled() && !h.cancel.is_cancelled())
        else {
            return;
        };
        // Queue admission is on the indexing notification path, but summary
        // generation must never make the primary document index fail. Retry a
        // transient SQLite error briefly before giving up and logging the loss.
        for attempt in 0..4 {
            match super::repository::enqueue_work(&hook.database, document_id).await {
                Ok(()) => {
                    hook.wake.notify_one();
                    return;
                }
                Err(error) if attempt < 3 => {
                    let delay = std::time::Duration::from_millis(100 * (1 << attempt));
                    tracing::warn!(%error, document_id, attempt = attempt + 1, ?delay, "Summary queue admission failed; retrying");
                    tokio::select! {
                        biased;
                        _ = hook.cancel.cancelled() => return,
                        _ = tokio::time::sleep(delay) => {},
                    }
                }
                Err(error) => {
                    tracing::error!(%error, document_id, "Could not persist summary request after retries");
                }
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.hook()
            .is_some_and(|h| h.use_case.is_enabled() && !h.cancel.is_cancelled())
    }

    pub async fn notify_document_at_path(&self, database: &Database, path: &Path) {
        if !self.is_active() {
            return;
        }
        match super::repository::document_id_at_path(database, path).await {
            Ok(Some(id)) => self.notify_document_indexed(&id).await,
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "Could not resolve summary document"),
        }
    }

    /// Complete cleanup while summary ids still exist. The shared operation lock
    /// prevents an in-flight generation from publishing vectors after deletion.
    pub async fn notify_document_deleted(&self, document_id: &str) {
        let Some(hook) = self.hook() else {
            return;
        };
        // A delete must not wait through every section's model timeout, so it
        // interrupts model work whichever document that is for. The
        // unacknowledged job stays durable for later retry.
        hook.generation_cancel.lock().cancel();
        let _operation = hook.operation.lock().await;
        if let Err(error) = super::repository::remove_work(&hook.database, document_id).await {
            tracing::warn!(%error, "Could not clear summary request");
        }
        if let Err(error) = hook.use_case.forget(document_id).await {
            tracing::warn!(%error, document_id, "Could not remove document summaries");
        }
    }
}

#[async_trait]
impl DocumentIndexObserver for SummaryTrigger {
    async fn document_indexed(&self, document_id: &str) {
        self.notify_document_indexed(document_id).await;
    }

    async fn document_deleted(&self, document_id: &str) {
        self.notify_document_deleted(document_id).await;
    }
}

async fn run(hook: Arc<Hook>) {
    loop {
        if hook.cancel.is_cancelled() {
            break;
        }
        let cleanup_result = {
            let _operation = tokio::select! {
                biased;
                _ = hook.cancel.cancelled() => break,
                guard = hook.operation.lock() => guard,
            };
            hook.use_case.drain_vector_cleanups().await
        };
        if let Err(error) = cleanup_result {
            tracing::warn!(%error, "Summary vector cleanup failed; tombstones retained for retry");
            tokio::select! {
                biased;
                _ = hook.cancel.cancelled() => break,
                _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {},
            }
            continue;
        }
        match super::repository::next_work(&hook.database).await {
            Ok(Some((id, revision))) => {
                let _operation = tokio::select! {
                    biased;
                    _ = hook.cancel.cancelled() => break,
                    guard = hook.operation.lock() => guard,
                };
                let generation_cancel = hook.generation_cancel.lock().clone();
                let result = hook.use_case.run(&id, &revision, &generation_cancel).await;
                *hook.generation_cancel.lock() = hook.cancel.child_token();
                match result {
                    Ok(super::use_cases::generate_summaries::SummaryRun::Paused) => {
                        // Its share done: to the back of the queue, so other
                        // documents get a turn before it resumes.
                        if let Err(error) =
                            super::repository::requeue_work(&hook.database, &id, &revision).await
                        {
                            tracing::warn!(%error, "Could not requeue summary work");
                        }
                        continue;
                    }
                    Ok(super::use_cases::generate_summaries::SummaryRun::Published(_)) => {
                        if let Err(error) =
                            super::repository::acknowledge_work(&hook.database, &id, &revision)
                                .await
                        {
                            tracing::warn!(%error, "Could not acknowledge summary work");
                        }
                        continue;
                    }
                    Err(error) => {
                        tracing::warn!(%error, document_id = id, "Summary failed; retained for retry");
                        let _ = super::repository::defer_work(&hook.database, &id, &revision).await;
                    }
                }
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "Could not read summary queue"),
        }
        tokio::select! {
            biased;
            _ = hook.cancel.cancelled() => break,
            _ = hook.wake.notified() => {},
            _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {},
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::summaries::repository::SqliteSummaryRepository;
    use crate::features::summaries::runtime::SummaryRuntimePort;
    use crate::features::summaries::source::{SummarySource, SummarySourcePort};
    use crate::infrastructure::vector_index::USearchVectorIndex;
    use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
    use lattice_core::application::ports::vector_search_port::VectorSearchPort;
    use lattice_core::application::ports::{EmbeddingPort, LLMPort};
    use lattice_core::shared::error::Result;
    use std::time::Duration;

    const TEST_DIM: usize = 8;
    const TEST_IDENTITY: &str = "trigger-test-embedder:v1";

    struct GatedLlm {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    #[async_trait]
    impl lattice_core::application::ports::CompletionPort for GatedLlm {
        async fn complete(&self, _request: &CompletionRequest) -> Result<CompletionResponse> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(CompletionResponse::from_text(
                r#"{"summary":"Manual overview.","topics":["preflight"]}"#,
            ))
        }

        async fn is_ready(&self) -> Result<bool> {
            Ok(true)
        }
    }

    impl lattice_core::application::ports::ModelCapabilities for GatedLlm {
        fn model_name(&self) -> &str {
            "gated"
        }

        fn max_context_tokens(&self) -> usize {
            8192
        }

        fn enforces(
            &self,
            _schema: &lattice_core::application::services::model_contract::shape::Schema,
        ) -> bool {
            false
        }
    }

    impl lattice_core::application::ports::TokenCounting for GatedLlm {
        fn count_tokens(&self, text: &str) -> usize {
            text.split_whitespace().count()
        }
    }

    impl lattice_core::application::ports::BackendTelemetry for GatedLlm {}

    impl lattice_core::application::ports::PromptCacheControl for GatedLlm {}

    struct UnitEmbedder;

    #[async_trait]
    impl EmbeddingPort for UnitEmbedder {
        async fn embed_single(&self, _text: &str) -> Result<Vec<f32>> {
            let mut v = vec![0.0_f32; TEST_DIM];
            v[0] = 1.0;
            Ok(v)
        }

        async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
            let mut out = Vec::with_capacity(texts.len());
            for text in texts {
                out.push(self.embed_single(text).await?);
            }
            Ok(out)
        }

        fn model_identity(&self) -> String {
            TEST_IDENTITY.to_string()
        }

        fn dimension(&self) -> usize {
            TEST_DIM
        }

        async fn is_ready(&self) -> Result<bool> {
            Ok(true)
        }
    }

    struct StubRuntime {
        llm: Arc<dyn LLMPort>,
    }

    #[async_trait]
    impl SummaryRuntimePort for StubRuntime {
        async fn utility_llm(&self) -> Option<Arc<dyn LLMPort>> {
            Some(Arc::clone(&self.llm))
        }

        async fn embedder(&self) -> Option<Arc<dyn EmbeddingPort>> {
            Some(Arc::new(UnitEmbedder))
        }
    }

    struct StaticSource;

    #[async_trait]
    impl SummarySourcePort for StaticSource {
        async fn load(&self, document_id: &str) -> Result<Option<SummarySource>> {
            Ok(Some(SummarySource {
                document_id: document_id.to_owned(),
                title: format!("Document {document_id}"),
                body: "Preflight, engine start, and emergency procedures.".into(),
                cluster_label: None,
                sections: Vec::new(),
                unsectioned: String::new(),
            }))
        }
    }

    async fn test_db() -> Database {
        let pool = lattice_core::shared::testing::sqlite::migrated_in_memory()
            .await
            .unwrap();
        sqlx::query("PRAGMA foreign_keys = ON")
            .execute(&pool)
            .await
            .unwrap();
        for (id, name) in [("doc-1", "manual.pdf"), ("doc-2", "primer.pdf")] {
            sqlx::query(
                "INSERT INTO documents (id, file_path, file_name, size_bytes, modified_at, checksum) \
                 VALUES (?, ?, ?, 1, '2026-09-16', ?)",
            )
            .bind(id)
            .bind(format!("/library/{name}"))
            .bind(name)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
        Database::new(pool)
    }

    #[tokio::test]
    async fn deleting_another_document_does_not_wait_for_the_running_summary() {
        let db = test_db().await;
        let index: Arc<dyn VectorSearchPort> =
            Arc::new(USearchVectorIndex::new(TEST_DIM, None).unwrap());
        let started = Arc::new(Notify::new());
        let llm = Arc::new(GatedLlm {
            started: Arc::clone(&started),
            release: Arc::new(Notify::new()),
        });
        let use_case = Arc::new(GenerateDocumentSummariesUseCase::new(
            true,
            TEST_IDENTITY,
            Arc::new(StaticSource),
            Arc::new(SqliteSummaryRepository::new(db.clone())),
            Arc::clone(&index),
            Arc::new(StubRuntime { llm }),
        ));
        let background = BackgroundTasks::default();
        let trigger = SummaryTrigger::new();
        trigger.register_post_index_hook(use_case, db.clone(), &background);

        trigger.notify_document_indexed("doc-1").await;
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("doc-1 summary run must start");

        // The model call is never released, so the delete has to stop it.
        tokio::time::timeout(
            Duration::from_secs(5),
            trigger.notify_document_deleted("doc-2"),
        )
        .await
        .expect("a delete must not wait for another document's model calls");

        let mut read = db.begin_read().await.unwrap();
        let queued: Vec<String> = sqlx::query_scalar("SELECT document_id FROM summary_work_queue")
            .fetch_all(&mut *read)
            .await
            .unwrap();
        read.commit().await.unwrap();
        assert_eq!(queued, ["doc-1"], "the interrupted work is kept for retry");

        trigger.clear_post_index_hook();
        background.close();
        background.wait().await;
    }

    #[tokio::test]
    async fn deleting_active_document_cancels_its_summary_run() {
        let db = test_db().await;
        let index: Arc<dyn VectorSearchPort> =
            Arc::new(USearchVectorIndex::new(TEST_DIM, None).unwrap());
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let llm = Arc::new(GatedLlm {
            started: Arc::clone(&started),
            release,
        });
        let use_case = Arc::new(GenerateDocumentSummariesUseCase::new(
            true,
            TEST_IDENTITY,
            Arc::new(StaticSource),
            Arc::new(SqliteSummaryRepository::new(db.clone())),
            Arc::clone(&index),
            Arc::new(StubRuntime { llm }),
        ));
        let background = BackgroundTasks::default();
        let trigger = SummaryTrigger::new();
        trigger.register_post_index_hook(use_case, db, &background);

        trigger.notify_document_indexed("doc-1").await;
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("doc-1 summary run must start");

        // Deletion stops the run rather than waiting for the gated LLM call.
        tokio::time::timeout(
            Duration::from_secs(5),
            trigger.notify_document_deleted("doc-1"),
        )
        .await
        .expect("deleting the document being summarized must not wait for the model");
        assert_eq!(index.count(), 0);

        trigger.clear_post_index_hook();
        background.close();
        background.wait().await;
    }
}
