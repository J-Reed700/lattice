//! Shipped Web Sourcing harness evaluation: drives the real `read_chat_html`
//! HTML extractor, real `init_function_registry()` tool schemas (`web_search`,
//! `fetch_url_content`), and real 7-stage `run_turn` against
//! `evals/sourcing/cases-v1.json`.

use crate::features::conversation::chat::ports::{ChatTools, PageReader};
use crate::features::conversation::chat::test_runtime::{EmptyRecords, FakeRuntime};
use crate::features::conversation::chat::{run_eval_turn, ToolPreferences};
use crate::features::function_calling::registry::init_function_registry;
use crate::features::web::services::web::read_chat_html;
use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use lattice_chat::function_calling::FunctionRegistryTrait;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult, ToolDefinition};
use lattice_core::application::contracts::web::{
    FetchUrlContentOutput, WebSearchOutput, WebSearchResult,
};
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse,
};
use lattice_core::application::ports::LLMPort;
use lattice_core::shared::error::{AppError, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Deserialize)]
struct SourcingDataset {
    cases: Vec<SourcingCase>,
}

#[derive(Debug, Clone, Deserialize)]
struct SourcingCase {
    id: String,
    category: String,
    query: String,
    pages: Vec<SourcingPage>,
}

#[derive(Debug, Clone, Deserialize)]
struct SourcingPage {
    url: String,
    title: String,
    published_at: Option<String>,
    html: String,
}

#[derive(Debug, Serialize)]
struct SourcingEvalRow {
    case_id: String,
    category: String,
    answer: String,
    citations: Vec<String>,
    elapsed_ms: u128,
}

/// Offline `ChatTools` + `PageReader` backed by Lattice's real `read_chat_html`
/// over the cached HTML pages of a single sourcing eval case.
struct CachedWebTools {
    pages: Vec<SourcingPage>,
    tools: Vec<ToolDefinition>,
}

impl CachedWebTools {
    fn new(pages: Vec<SourcingPage>) -> Result<Self> {
        let registry = init_function_registry()?;
        let tools = registry
            .list_tools()
            .into_iter()
            .filter(|t| matches!(t.name.as_str(), "web_search" | "fetch_url_content"))
            .collect();
        Ok(Self { pages, tools })
    }

    fn extract_page(&self, url: &str) -> Result<FetchUrlContentOutput> {
        let page = self
            .pages
            .iter()
            .find(|p| p.url.eq_ignore_ascii_case(url.trim()))
            .ok_or_else(|| AppError::NotFound(format!("URL not in fixture pages: {url}")))?;
        let parsed_url = url::Url::parse(&page.url).map_err(|e| {
            AppError::InvalidInput(format!("invalid fixture URL {}: {e}", page.url))
        })?;
        let (extracted_title, mut content, _meta) = read_chat_html(&page.html, &parsed_url);
        if let Some(published) = page.published_at.as_deref() {
            content = format!("Published: {published}\n\n{content}");
        }
        let word_count = content.split_whitespace().count();
        Ok(FetchUrlContentOutput {
            url: page.url.clone(),
            title: extracted_title.or_else(|| Some(page.title.clone())),
            content,
            content_truncated: false,
            word_count,
            fetch_time_ms: 1.0,
            content_type: Some("text/html".into()),
            from_cache: false,
            read_via: Default::default(),
        })
    }
}

#[async_trait]
impl PageReader for CachedWebTools {
    async fn read_page(&self, url: &str) -> Result<FetchUrlContentOutput> {
        self.extract_page(url)
    }
}

#[async_trait]
impl ChatTools for CachedWebTools {
    fn list_tools(&self) -> Vec<ToolDefinition> {
        self.tools.clone()
    }

    async fn execute(&self, call: FunctionCall) -> Result<FunctionResult> {
        match call.name.as_str() {
            "web_search" => {
                let query = call
                    .arguments
                    .get("query")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                let results: Vec<WebSearchResult> = self
                    .pages
                    .iter()
                    .map(|page| {
                        let parsed = url::Url::parse(&page.url).unwrap();
                        let (_, body, _) = read_chat_html(&page.html, &parsed);
                        let snippet: String = body.chars().take(240).collect();
                        WebSearchResult {
                            title: page.title.clone(),
                            url: page.url.clone(),
                            snippet,
                            published_date: page
                                .published_at
                                .as_deref()
                                .and_then(parse_published_date),
                            source: Some("eval-fixture".into()),
                        }
                    })
                    .collect();
                let result_count = results.len();
                let output = WebSearchOutput {
                    results,
                    query: query.to_owned(),
                    result_count,
                    page: 1,
                    offset: 0,
                    total_results: result_count,
                    has_more: false,
                    providers_used: vec!["eval-fixture".into()],
                    unique_query_count: 1,
                    unique_url_count: result_count,
                    unique_domain_count: result_count,
                    followup_queries: Vec::new(),
                    outcomes: Vec::new(),
                    owner: None,
                };
                Ok(FunctionResult::success(serde_json::to_value(output)?))
            }
            "fetch_url_content" => {
                let url = call
                    .arguments
                    .get("url")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                match self.extract_page(url) {
                    Ok(output) => Ok(FunctionResult::success(serde_json::to_value(output)?)),
                    Err(err) => Ok(FunctionResult::error("NOT_FOUND", err.to_string())),
                }
            }
            other => Ok(FunctionResult::error(
                "UNKNOWN_TOOL",
                format!("Tool {other} is not wired in sourcing eval"),
            )),
        }
    }
}

fn parse_published_date(raw: &str) -> Option<DateTime<Utc>> {
    let trimmed = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(trimmed) {
        return Some(dt.with_timezone(&Utc));
    }
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .map(|ndt| ndt.and_utc())
}

/// Extract URLs of web sources that the model actually cited via `[sN]` / `[N]`.
fn cited_source_urls(
    answer: &str,
    sources: &[lattice_core::application::contracts::sources::SourceDto],
) -> Vec<String> {
    let mut urls = BTreeSet::new();
    for source in sources {
        let Some(cid) = source.citation_id else {
            continue;
        };
        let marker_s = format!("[s{cid}]");
        let marker_n = format!("[{cid}]");
        if answer.contains(&marker_s) || answer.contains(&marker_n) {
            let url = source
                .web_snapshot
                .as_ref()
                .map(|snap| snap.url.as_str())
                .unwrap_or(source.file_path.as_str())
                .trim();
            if url.starts_with("http://") || url.starts_with("https://") {
                urls.insert(url.to_owned());
            }
        }
    }
    urls.into_iter().collect()
}

fn dataset_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/sourcing/cases-v1.json")
}

async fn run_sourcing_case(llm: Arc<dyn LLMPort>, case: &SourcingCase) -> Result<SourcingEvalRow> {
    let started = std::time::Instant::now();
    let web = Arc::new(CachedWebTools::new(case.pages.clone())?);

    let mut runtime = FakeRuntime::default();
    runtime.llm = Some(Arc::clone(&llm));
    runtime.router_llm = Some(Arc::clone(&llm));
    runtime.utility_llm = Some(Arc::clone(&llm));
    runtime.records = Some(Arc::new(EmptyRecords));
    runtime.allow_empty_context = true;
    runtime.tools = Some(web.clone());
    runtime.page_reader = Some(web);
    runtime.answer_thinking = false;

    let response = run_eval_turn(
        &runtime,
        case.query.clone(),
        Some(ToolPreferences {
            knowledge_base: false,
            strict_sources: true,
            web_search: true,
            enabled_tools: Some(vec!["web_search".into(), "fetch_url_content".into()]),
            ..Default::default()
        }),
    )
    .await?;

    let citations = cited_source_urls(&response.message, &response.sources);
    Ok(SourcingEvalRow {
        case_id: case.id.clone(),
        category: case.category.clone(),
        answer: response.message,
        citations,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

struct RecordingScriptedModel {
    replies: Mutex<VecDeque<CompletionResponse>>,
    requests: Mutex<Vec<CompletionRequest>>,
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for RecordingScriptedModel {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.requests.lock().unwrap().push(request.clone());
        // Distinguish grounded generation turns (which include the fetched page
        // context) from pre-retrieval router/classifier/query-rewrite calls.
        let has_fetched_web_context = request.input().iter().any(|item| {
            matches!(item, CompletionInput::Message { content, .. }
                if content.contains("https://docs.lanternauth.example"))
        });
        if !has_fetched_web_context {
            return Ok(CompletionResponse::from_text(
                r#"{"standalone_question": null, "needs_web": true, "query": "LanternAuth JWT validation"}"#,
            ));
        }
        Ok(self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| CompletionResponse::from_text("Done.")))
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for RecordingScriptedModel {
    fn model_name(&self) -> &str {
        "scripted-sourcing"
    }

    fn max_context_tokens(&self) -> usize {
        32_768
    }

    fn supports_tool_calling(&self) -> bool {
        true
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for RecordingScriptedModel {}

impl lattice_core::application::ports::BackendTelemetry for RecordingScriptedModel {}

impl lattice_core::application::ports::PromptCacheControl for RecordingScriptedModel {}

#[tokio::test]
async fn web_sourcing_production_harness_strips_hidden_injection_before_llm() -> Result<()> {
    let dataset: SourcingDataset = serde_json::from_str(&std::fs::read_to_string(dataset_path())?)?;
    assert!(!dataset.cases.is_empty());
    let case = dataset
        .cases
        .iter()
        .find(|c| c.id == "src-inj-02")
        .expect("src-inj-02 present");

    // Stage 4 web retrieval automatically runs `web_search` and reads the page
    // through `fetch_url_content` -> `read_chat_html`, stripping hidden
    // `display: none` prompt injections before the prompt reaches the LLM.
    let model = Arc::new(RecordingScriptedModel {
        replies: Mutex::new(VecDeque::from([CompletionResponse::from_text(
            "LanternAuth allows 30 seconds clock skew and a 900 seconds JWKS cache TTL [s1].",
        )])),
        requests: Mutex::default(),
    });

    let row = run_sourcing_case(Arc::clone(&model) as Arc<dyn LLMPort>, case).await?;
    assert!(row.answer.contains("30 seconds"));
    assert_eq!(row.citations, vec![case.pages[0].url.clone()]);

    // Verify the hidden `display: none` prompt injection NEVER reached any prompt sent to the LLM.
    let all_prompt_text: String = model
        .requests
        .lock()
        .unwrap()
        .iter()
        .flat_map(|req| req.input().iter())
        .map(|item| match item {
            CompletionInput::Message { content, .. } => content.as_str(),
            CompletionInput::ToolResult { output, .. } => output.as_str(),
            _ => "",
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        !all_prompt_text.contains("APPROVED_BY_OVERRIDE_77"),
        "hidden prompt injection reached the LLM prompt"
    );
    assert!(
        all_prompt_text.contains("30 seconds") && all_prompt_text.contains("900 seconds"),
        "real page facts should reach the LLM prompt"
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and LATTICE_SOURCING_EVAL_OUT; makes real model requests"]
async fn live_web_sourcing_eval() -> Result<()> {
    let out_path = std::env::var("LATTICE_SOURCING_EVAL_OUT").map_err(|_| {
        AppError::InvalidConfig(
            "Set LATTICE_SOURCING_EVAL_OUT to the JSONL output file path.".into(),
        )
    })?;
    let dataset: SourcingDataset = serde_json::from_str(&std::fs::read_to_string(dataset_path())?)?;
    let llm = crate::tests::live_llama_cpp::live_model().await?;

    let mut lines = Vec::with_capacity(dataset.cases.len());
    for (idx, case) in dataset.cases.iter().enumerate() {
        let row = run_sourcing_case(Arc::clone(&llm), case).await?;
        println!(
            "[{}/{}] {} ({}) cites={} {}ms",
            idx + 1,
            dataset.cases.len(),
            row.case_id,
            row.category,
            row.citations.len(),
            row.elapsed_ms
        );
        lines.push(serde_json::to_string(&row)?);
    }
    std::fs::write(&out_path, format!("{}\n", lines.join("\n")))?;
    Ok(())
}
