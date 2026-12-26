use crate::features::conversation::chat::reply_text::{markers, ReplyText};
use crate::features::conversation::chat::retrieval::source_names::name_sources;
use crate::features::conversation::chat::verification::judge::ClaimJudge;
use crate::features::conversation::chat::verification::{
    GroundingReport, GroundingVerifier, VerificationMethod,
};
use async_trait::async_trait;
use lattice_core::application::contracts::sources::SourceDto;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse, LLMPort};
use lattice_core::application::services::claim_verification::ClaimVerdict;
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::shared::error::Result;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const EXPLAINED_CONTRADICTION: &str =
    "contradicted\nReason: The claim says improved; the source says reduced.\nSource quote: Across both seasons, salicylic acid treatment reduced measured cold tolerance in blueberry plants by 12 percent relative to untreated controls.";

fn source(content: &str) -> SourceDto {
    SourceDto {
        page_number: None,
        from_ocr: false,
        document_id: "doc-1".to_string(),
        chunk_id: "chunk-1".to_string(),
        content: content.to_string(),
        score: 0.9,
        path: None,
        position: None,
        file_name: "notes.md".to_string(),
        file_path: "/notes/notes.md".to_string(),
        mime_type: "text/plain".to_string(),
        category: "Text File".to_string(),
        file_size_bytes: 100,
        modified_at: "2025-01-01T00:00:00Z".to_string(),
        excerpt: None,
        highlights: None,
        section: None,
        chunk_index: None,
        chunk_excerpts: None,
        citation_id: Some(1),
        web_snapshot: None,
    }
}

struct ScriptedLlm {
    replies: Vec<String>,
    calls: AtomicUsize,
    delay: Duration,
}

#[async_trait]
trait VerifyText {
    async fn verify_text(&self, text: &str, sources: &[SourceDto]) -> GroundingReport;
}

#[async_trait]
impl VerifyText for GroundingVerifier {
    async fn verify_text(&self, text: &str, sources: &[SourceDto]) -> GroundingReport {
        let names = Arc::new(TurnNames::unstored());
        let mut named = sources.to_vec();
        let _ = name_sources(&names, &mut named);
        let built = ReplyText::read(&names, markers(None), text);
        self.verify(&built, &named).await
    }
}

impl ScriptedLlm {
    fn new(replies: Vec<&str>) -> Self {
        Self {
            replies: replies.into_iter().map(str::to_string).collect(),
            calls: AtomicUsize::new(0),
            delay: Duration::ZERO,
        }
    }

    fn with_delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    fn call_count(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for ScriptedLlm {
    async fn complete(&self, _request: &CompletionRequest) -> Result<CompletionResponse> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        let next = self
            .replies
            .get(call)
            .or_else(|| self.replies.last())
            .cloned()
            .unwrap_or_default();
        Ok(CompletionResponse::from_text(next))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for ScriptedLlm {
    fn model_name(&self) -> &str {
        "scripted"
    }

    fn max_context_tokens(&self) -> usize {
        8192
    }

    fn provider_name(&self) -> &str {
        "scripted"
    }

    fn enforces(
        &self,
        _: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for ScriptedLlm {}

impl lattice_core::application::ports::BackendTelemetry for ScriptedLlm {}

impl lattice_core::application::ports::PromptCacheControl for ScriptedLlm {}

#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and a reachable model"]
async fn live_grounding_adversarial_regressions() {
    use crate::features::llm::llama_cpp::LlamaCppLlm;
    let config = crate::tests::live_llama_cpp::settings().unwrap();
    let header = crate::tests::live_llama_cpp::header(&config.llama_cpp.auth_header_name).unwrap();
    let llm = LlamaCppLlm::new(&config, header).unwrap().into_port().await;
    let verifier = GroundingVerifier::new(Some(llm));
    let evidence =
        source("The design workspace retains hourly file versions for 14 days before expiration.");
    for (name, answer, expected, judged) in [
        ("supported", "The design workspace retains hourly file versions for 14 days before expiration [s1].", ClaimVerdict::Supported, true),
        ("wrong_number", "The design workspace retains hourly file versions for 30 days before expiration [s1].", ClaimVerdict::Contradicted, true),
        ("negation", "The design workspace does not retain hourly file versions for 14 days before expiration [s1].", ClaimVerdict::Contradicted, true),
        ("invented_citation", "The design workspace retains hourly file versions for 14 days before expiration [s99].", ClaimVerdict::Unsupported, false),
    ] {
        let report = verifier.verify_text(answer, std::slice::from_ref(&evidence)).await;
        println!("{name}: {}", report.metadata_json());
        assert_eq!(report.claims_evaluated, 1, "{name}");
        assert_eq!(report.claims[0].verdict, expected, "{name}");
        assert_eq!(report.judge_used, judged, "{name}: a fallback is not a semantic judgment");
    }
}

/// A judge over `llm`, behind a scheduler with `slots` slots: how many
/// claims run side by side is the backend's decision, not the judge's.
fn scheduled_judge(llm: Arc<ScriptedLlm>, slots: usize) -> ClaimJudge {
    use crate::features::llm::fitting::PortBackend;
    use crate::features::llm::scheduler::{BackendCapacity, InferenceScheduler, ScheduledLlm};
    let scheduler = Arc::new(InferenceScheduler::new(
        "judge-test",
        BackendCapacity::concurrent(slots),
    ));
    ClaimJudge::new(
        Arc::new(ScheduledLlm::new(Arc::new(PortBackend(llm)), scheduler)) as Arc<dyn LLMPort>,
    )
}

/// A slow judge is not a failed one: three two-minute calls in a row are all
/// judged, and none is left unverified for want of time.
#[tokio::test(start_paused = true)]
async fn a_slow_judge_still_judges_every_claim() {
    let response = "Yields rose by 42 percent in treated plots [s1].\n\
                        Frost damage fell by 18 percent in treated plots [s1].\n\
                        Harvest weight increased by 7 percent in treated plots [s1].";
    let sources = vec![source(
        "Treated plots recorded changes in yields, frost damage, and harvest weight across the trial.",
    )];

    let llm = Arc::new(
        ScriptedLlm::new(vec![EXPLAINED_CONTRADICTION]).with_delay(Duration::from_secs(120)),
    );
    let verifier = GroundingVerifier::with_judge(scheduled_judge(Arc::clone(&llm), 1));

    let started = tokio::time::Instant::now();
    let report = verifier.verify_text(response, &sources).await;

    assert!(
        started.elapsed() >= Duration::from_secs(360),
        "the calls ran in a row"
    );
    assert_eq!(llm.call_count(), 3);
    assert_eq!(report.claims_evaluated, 3);
    for claim in &report.claims {
        assert_eq!(claim.method, VerificationMethod::Judge);
        assert_ne!(claim.verdict, ClaimVerdict::Unverified);
        assert_eq!(claim.unverified_reason, None);
    }
    assert_eq!(report.metadata_json()["verdictCounts"]["unverified"], 0);
}

/// The same three claims and a backend with room for them: judged side by
/// side rather than in a row.
#[tokio::test]
async fn concurrent_calls_judge_claims_side_by_side() {
    let response = "Yields rose by 42 percent in treated plots [s1].\n\
                        Frost damage fell by 18 percent in treated plots [s1].\n\
                        Harvest weight increased by 7 percent in treated plots [s1].";
    let sources = vec![source(
        "Treated plots recorded changes in yields, frost damage, and harvest weight across the trial.",
    )];

    let llm = Arc::new(
        ScriptedLlm::new(vec![EXPLAINED_CONTRADICTION]).with_delay(Duration::from_millis(200)),
    );
    // Four slots: three for the judge, one kept for the user's next turn.
    let verifier = GroundingVerifier::with_judge(scheduled_judge(Arc::clone(&llm), 4));

    let started = std::time::Instant::now();
    let report = verifier.verify_text(response, &sources).await;

    assert_eq!(llm.call_count(), 3);
    assert!(
        report
            .claims
            .iter()
            .all(|claim| claim.method == VerificationMethod::Judge),
        "every claim was judged: {:?}",
        report.claims.iter().map(|c| c.method).collect::<Vec<_>>()
    );
    assert!(
        started.elapsed() < Duration::from_millis(600),
        "three 200ms calls ran side by side, not in a row"
    );
}
