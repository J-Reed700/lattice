//! Summary-tier behaviour inside the retrieval planner: what the planner is
//! shown, and who gets to choose the opening documents.

use super::*;
use lattice_core::application::ports::llm_port::{CompletionRequest, CompletionResponse};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;

/// Replays one canned plan and records what it was asked.
struct SummaryPlannerStub {
    response: String,
    window: usize,
    prompts: std::sync::Mutex<Vec<String>>,
}

impl SummaryPlannerStub {
    fn new(response: &str) -> Self {
        Self {
            response: response.to_string(),
            window: 32_000,
            prompts: std::sync::Mutex::new(Vec::new()),
        }
    }

    fn with_window(mut self, window: usize) -> Self {
        self.window = window;
        self
    }

    fn last_prompt(&self) -> String {
        self.prompts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .last()
            .cloned()
            .unwrap_or_default()
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for SummaryPlannerStub {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        Ok(CompletionResponse::from_text(
            self.respond(request.user_text()).await?,
        ))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for SummaryPlannerStub {
    fn model_name(&self) -> &str {
        "summary-planner-stub"
    }

    fn max_context_tokens(&self) -> usize {
        self.window
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for SummaryPlannerStub {
    fn count_tokens(&self, text: &str) -> usize {
        text.split_whitespace().count()
    }
}

impl lattice_core::application::ports::BackendTelemetry for SummaryPlannerStub {}

impl lattice_core::application::ports::PromptCacheControl for SummaryPlannerStub {}
impl SummaryPlannerStub {
    async fn respond(&self, prompt: &str) -> Result<String> {
        self.prompts
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(prompt.to_string());
        Ok(self.response.clone())
    }
}

fn document(id: &str, name: &str) -> CorpusDocument {
    CorpusDocument {
        id: id.into(),
        name: name.into(),
        opening: "Opening line".into(),
        chapter_number: None,
        source_context: None,
        sections: Vec::new(),
    }
}

fn catalog() -> Vec<CorpusDocument> {
    vec![document("doc-1", "Manual"), document("doc-2", "Primer")]
}

fn summaries(entries: &[(&str, &str)]) -> HashMap<String, String> {
    entries
        .iter()
        .map(|(id, text)| ((*id).to_string(), (*text).to_string()))
        .collect()
}

const PLAN: &str = r#"{"queries":[{"query":"engine start"}],"opening_document_ids":[],"start_at_beginning":"false"}"#;

#[tokio::test]
async fn the_catalog_carries_summaries_when_the_tier_has_them() {
    let stub = SummaryPlannerStub::new(PLAN);
    let catalog = catalog();
    plan(
        &stub,
        "how do I start the engine",
        None,
        &catalog,
        &summaries(&[("doc-1", "A manual about preflight and engine start.")]),
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let prompt = stub.last_prompt();
    assert!(prompt.contains("A manual about preflight and engine start."));
    // A document with no summary is still offered, just without one.
    assert!(prompt.contains("Primer"));
    assert_eq!(prompt.matches("\"summary\"").count(), 1);
}

#[tokio::test]
async fn an_empty_summary_map_reproduces_the_plain_catalog() {
    let with_tier = SummaryPlannerStub::new(PLAN);
    let catalog = catalog();
    plan(
        &with_tier,
        "engine start",
        None,
        &catalog,
        &HashMap::new(),
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let without_tier = SummaryPlannerStub::new(PLAN);
    plan(
        &without_tier,
        "engine start",
        None,
        &catalog,
        &HashMap::new(),
        &PlannerTurn::with_health(&PlannerHealth::default()),
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(with_tier.last_prompt(), without_tier.last_prompt());
    assert!(!with_tier.last_prompt().contains("\"summary\""));
}

/// A summary is clipped only when the planner's window cannot hold its row
/// whole: a 32K window shows a 4,000-word summary in full, a 3,000-token
/// window shows its compact start.
#[tokio::test]
async fn a_catalog_summary_is_clipped_only_when_the_window_cannot_hold_it() {
    let catalog = catalog();
    let long = "word ".repeat(4_000);
    let prompt_on = |stub: SummaryPlannerStub| {
        let (catalog, long) = (&catalog, &long);
        async move {
            plan(
                &stub,
                "engine start",
                None,
                catalog,
                &summaries(&[("doc-1", long)]),
                &PlannerTurn::with_health(&PlannerHealth::default()),
                &CancellationToken::new(),
            )
            .await
            .unwrap();
            stub.last_prompt()
        }
    };
    let wide = prompt_on(SummaryPlannerStub::new(PLAN)).await;
    assert!(wide.contains(long.trim_end()), "the whole summary is shown");
    let narrow = prompt_on(SummaryPlannerStub::new(PLAN).with_window(3_000)).await;
    assert!(narrow.len() < long.len(), "the summary is clipped");
}

#[test]
fn whole_document_intent_covers_both_phrase_families() {
    assert!(whole_document_intent("Where do I start with this?"));
    assert!(whole_document_intent("What is this document about"));
    assert!(whole_document_intent("Give me an overview"));
    // The ordered-learning phrases count too — they are the same question.
    assert!(whole_document_intent("help me learn this material"));
    assert!(!whole_document_intent(
        "What is the stall speed at 5000 feet?"
    ));
}

#[test]
fn summary_openings_replace_the_planner_choice_only_for_whole_document_requests() {
    let catalog = catalog();
    let mut focused = CorpusSearchPlan {
        queries: vec!["stall speed".into()],
        opening_document_ids: vec!["doc-1".into()],
        start_at_beginning: false,
    };
    assert!(!apply_summary_openings(
        &mut focused,
        "What is the stall speed?",
        &["doc-2".to_string()],
        &catalog
    ));
    assert_eq!(focused.opening_document_ids, ["doc-1"]);

    let mut broad = CorpusSearchPlan {
        queries: vec!["overview".into()],
        opening_document_ids: vec!["doc-1".into()],
        start_at_beginning: false,
    };
    assert!(apply_summary_openings(
        &mut broad,
        "Where do I start?",
        &["doc-2".to_string(), "doc-1".to_string()],
        &catalog
    ));
    assert_eq!(broad.opening_document_ids, ["doc-2", "doc-1"]);
}

#[test]
fn a_start_at_beginning_plan_uses_summaries_even_without_a_matching_phrase() {
    let catalog = catalog();
    let mut plan = CorpusSearchPlan {
        queries: vec!["introduction".into()],
        opening_document_ids: Vec::new(),
        start_at_beginning: true,
    };
    assert!(apply_summary_openings(
        &mut plan,
        "teach me",
        &["doc-2".to_string()],
        &catalog
    ));
    assert_eq!(plan.opening_document_ids, ["doc-2"]);
}

#[test]
fn unknown_or_absent_summary_documents_leave_the_plan_alone() {
    let catalog = catalog();
    let mut plan = CorpusSearchPlan {
        queries: vec!["overview".into()],
        opening_document_ids: vec!["doc-1".into()],
        start_at_beginning: true,
    };
    assert!(!apply_summary_openings(
        &mut plan,
        "where do I start",
        &[],
        &catalog
    ));
    assert!(!apply_summary_openings(
        &mut plan,
        "where do I start",
        &["not-in-scope".to_string()],
        &catalog
    ));
    assert_eq!(plan.opening_document_ids, ["doc-1"]);
}

#[test]
fn explicit_reading_order_outranks_summary_similarity() {
    use lattice_core::domain::value_objects::source_context::{SourceContext, SourceGroup};

    let ordered = |id: &str, position: u32| CorpusDocument {
        source_context: Some(SourceContext {
            group: SourceGroup {
                id: "book".into(),
                title: "Book".into(),
                edition: None,
                description: None,
                ordered: true,
                structure: Default::default(),
            },
            position,
        }),
        ..document(id, id)
    };
    let catalog = vec![ordered("first", 0), ordered("second", 1)];
    let mut plan = CorpusSearchPlan {
        queries: vec!["overview".into()],
        opening_document_ids: Vec::new(),
        start_at_beginning: true,
    };
    // Similarity ranked the later chapter first; reading order puts it back.
    assert!(apply_summary_openings(
        &mut plan,
        "start at the beginning",
        &["second".to_string(), "first".to_string()],
        &catalog
    ));
    assert_eq!(plan.opening_document_ids, ["first", "second"]);
}
