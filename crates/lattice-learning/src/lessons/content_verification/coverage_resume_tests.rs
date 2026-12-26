use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

struct DisconnectDuringFidelity {
    inner: Model,
    jobs: JobStore,
    job: String,
    /// Where the job saves the lesson's fidelity findings.
    fidelity: String,
    fidelity_calls: AtomicUsize,
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for DisconnectDuringFidelity {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        let mut replies = Vec::new();
        for prompt in fixture_prompts(request) {
            replies.push(self.respond(&prompt).await?);
        }
        Ok(fixture_completion(request, replies))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for DisconnectDuringFidelity {
    fn model_name(&self) -> &str {
        self.inner.model_name()
    }

    fn max_context_tokens(&self) -> usize {
        self.inner.max_context_tokens()
    }

    fn enforces(
        &self,
        schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        self.inner.enforces(schema)
    }
}

impl lattice_core::application::ports::TokenCounting for DisconnectDuringFidelity {
    fn count_tokens(&self, text: &str) -> usize {
        self.inner.count_tokens(text)
    }
}

impl lattice_core::application::ports::BackendTelemetry for DisconnectDuringFidelity {}

impl lattice_core::application::ports::PromptCacheControl for DisconnectDuringFidelity {}
impl DisconnectDuringFidelity {
    async fn respond(&self, prompt: &str) -> Result<String> {
        if prompt.starts_with("Audit inventory fidelity.")
            && self.fidelity_calls.fetch_add(1, Ordering::Relaxed) == 1
        {
            // Disconnect only after the other concurrent passage has committed
            // its result. This deterministically exercises an unfinished batch.
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let saved = self
                        .jobs
                        .checkpoints_with_prefix(&self.job, &self.fidelity)
                        .await
                        .unwrap();
                    if !saved.is_empty() {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("A completed passage must be saved before its batch finishes");
            return Err(AppError::ServiceNotAvailable("fixture disconnect".into()));
        }
        self.inner.respond(prompt).await
    }
}

#[tokio::test]
async fn interrupted_coverage_reuses_each_completed_passage() -> Result<()> {
    let pool = crate::tests::pool().await?;
    let db = Database::new(pool.clone());
    let (repo, job, lesson) = batch_scheduler_tests::setup(&db).await?;
    let model = DisconnectDuringFidelity {
        inner: Model::new(),
        jobs: JobStore::new(db.clone()),
        job: job.clone(),
        fidelity: format!("{lesson}/coverage-fidelity-v4:"),
        fidelity_calls: AtomicUsize::new(0),
    };
    let mut content = vec![
        json!({"kind":"teaching","body":GOOD}),
        json!({"kind":"teaching","body":GOOD}),
    ];
    let inventory = Inventory {
        units: (0..2)
            .map(|index| UnitClaims {
                index,
                claims: vec![Claim {
                    quote: GOOD.into(),
                    statement: FIXED.into(),
                }],
                non_factual_reason: String::new(),
            })
            .collect(),
    };
    crate::lesson_drafts::run(&db, &repo, &job, &lesson, async {
        assert!(coverage::audit(&model, &content, &inventory).await.is_err());
        assert_eq!(model.fidelity_calls.load(Ordering::Relaxed), 2);
        Ok(())
    })
    .await?;
    // A new task-local context must recover the persisted results, not memory.
    crate::lesson_drafts::run(&db, &repo, &job, &lesson, async {
        let audited = coverage::audit(&model, &content, &inventory).await?;
        assert!(audited.units.iter().all(|unit| unit.complete));
        assert_eq!(model.fidelity_calls.load(Ordering::Relaxed), 3);
        coverage::audit(&model, &content, &inventory).await?;
        assert_eq!(model.fidelity_calls.load(Ordering::Relaxed), 3);
        content[1]["body"] = json!(format!("{GOOD} Follow these practice instructions."));
        coverage::audit(&model, &content, &inventory).await?;
        assert_eq!(model.fidelity_calls.load(Ordering::Relaxed), 4);
        Ok(())
    })
    .await
}
