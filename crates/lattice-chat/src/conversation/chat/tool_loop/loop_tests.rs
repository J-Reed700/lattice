//! The loop end to end against a scripted model and fake tools: the last
//! round's shape, calls run side by side, and condensing that lets a turn
//! read past its window.
use lattice_core::application::ports::ModelCapabilities as _;

use super::final_round::{OUT_OF_ROUNDS_INSTRUCTION, WINDOW_FULL_INSTRUCTION};
use super::research_notes::{scripted_answer, shown_in, CONDENSE_INSTRUCTION, NOTES_HEADER};
use super::*;
use crate::conversation::chat::cancellation;
use crate::conversation::chat::focus::FocusScope;
use crate::conversation::chat::ports::ChatTools;
use crate::conversation::chat::test_runtime::FakeRuntime;
use crate::conversation::chat::turn_record::{TurnRecorder, TurnStepDto, TurnStepState};
use crate::conversation::ConversationServiceTrait;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::llm_port::{
    CompletionRequest, CompletionResponse, ThinkingMode, ToolChoice,
};
use lattice_core::application::ports::LLMPort;
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const CONVERSATION: &str = "tool-loop-conversation";

/// One step of a model's script: a reply, a delayed reply, or a refused prompt.
enum Scripted {
    Reply(CompletionResponse),
    /// A reply that takes this long to write.
    After(Duration, CompletionResponse),
    /// The prompt refused before it was sent: this many tokens, counted
    /// exactly, against the reported window.
    Refuse(usize),
}

impl From<CompletionResponse> for Scripted {
    fn from(reply: CompletionResponse) -> Self {
        Self::Reply(reply)
    }
}

/// Answers rounds from a script and condensing requests by keeping the
/// sentences that carry a citation, or every sentence, keeping every request
/// it was sent.
struct Model {
    script: Mutex<VecDeque<Scripted>>,
    keep_everything: bool,
    requests: Mutex<Vec<CompletionRequest>>,
    /// The context window it reports.
    window: AtomicUsize,
}

impl Model {
    fn new<S: Into<Scripted>>(script: impl IntoIterator<Item = S>) -> Arc<Self> {
        Self::keeping(script, false)
    }

    fn keeping_everything<S: Into<Scripted>>(script: impl IntoIterator<Item = S>) -> Arc<Self> {
        Self::keeping(script, true)
    }

    fn keeping<S: Into<Scripted>>(
        script: impl IntoIterator<Item = S>,
        keep_everything: bool,
    ) -> Arc<Self> {
        Arc::new(Self {
            script: Mutex::new(script.into_iter().map(Into::into).collect()),
            keep_everything,
            requests: Mutex::default(),
            window: AtomicUsize::new(32_768),
        })
    }

    fn requests(&self) -> Vec<CompletionRequest> {
        self.requests.lock().unwrap().clone()
    }
}

fn is_condense_request(request: &CompletionRequest) -> bool {
    request.input().iter().any(|item| {
        matches!(item, CompletionInput::Message { role, content }
            if role == "system" && content.contains(CONDENSE_INSTRUCTION))
    })
}

/// What the model reads last: the final message or tool result.
fn last_text(request: &CompletionRequest) -> &str {
    match request.input().last() {
        Some(CompletionInput::Message { content, .. }) => content,
        Some(CompletionInput::ToolResult { output, .. }) => output,
        _ => "",
    }
}

#[async_trait::async_trait]
impl lattice_core::application::ports::CompletionPort for Model {
    async fn complete(&self, request: &CompletionRequest) -> Result<CompletionResponse> {
        self.requests.lock().unwrap().push(request.clone());
        if is_condense_request(request) {
            let keep_everything = self.keep_everything;
            return Ok(CompletionResponse::from_text(scripted_answer(
                &shown_in(request),
                |_| true,
                |sentence| keep_everything || sentence.contains('['),
            )));
        }
        let reply = self.script.lock().unwrap().pop_front();
        match reply {
            Some(Scripted::Reply(reply)) => Ok(reply),
            Some(Scripted::After(wait, reply)) => {
                tokio::time::sleep(wait).await;
                Ok(reply)
            }
            Some(Scripted::Refuse(prompt_tokens)) => Err(AppError::PromptExceedsWindow {
                prompt_tokens,
                window: self.max_context_tokens(),
                counted_exactly: true,
                message: "The prompt does not fit.".into(),
            }),
            // Out of script: wait to be stopped.
            None => std::future::pending().await,
        }
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for Model {
    fn model_name(&self) -> &str {
        "scripted"
    }

    fn max_context_tokens(&self) -> usize {
        self.window.load(Ordering::Relaxed)
    }

    fn enforces(
        &self,
        _schema: &lattice_core::application::services::model_contract::shape::Schema,
    ) -> bool {
        false
    }
}

impl lattice_core::application::ports::TokenCounting for Model {}

impl lattice_core::application::ports::BackendTelemetry for Model {}

impl lattice_core::application::ports::PromptCacheControl for Model {}

/// A reply that calls tools.
fn calls(calls: &[(&str, &str, Value)]) -> CompletionResponse {
    let calls: Vec<_> = calls
        .iter()
        .map(|(id, name, arguments)| CompletionInput::ToolCall {
            id: (*id).into(),
            name: (*name).into(),
            arguments: arguments.clone(),
        })
        .collect();
    CompletionResponse {
        tool_calls: calls.clone(),
        replay: calls,
        finish_reason: "tool_calls".into(),
        ..Default::default()
    }
}

fn reads(urls: &[&str]) -> CompletionResponse {
    let calls_made: Vec<_> = urls
        .iter()
        .enumerate()
        .map(|(index, url)| {
            (
                format!("read-{index}-{url}"),
                "fetch_url_content",
                json!({ "url": url }),
            )
        })
        .collect();
    calls(
        &calls_made
            .iter()
            .map(|(id, name, arguments)| (id.as_str(), *name, arguments.clone()))
            .collect::<Vec<_>>(),
    )
}

fn search(id: &str, query: &str) -> CompletionResponse {
    calls(&[(id, "web_search", json!({ "query": query }))])
}

/// A tool offered with the parameters these tests' calls write: a call keeps
/// only what its tool's schema lists.
fn tool(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        description: format!("The {name} tool."),
        parameters: json!({"type": "object", "properties": {
            "query": {"type": "string"},
            "url": {"type": "string"},
            "chunk": {"type": "string"},
        }}),
    }
}

const PAGE_A: &str = "https://pages.example/a";
const PAGE_B: &str = "https://pages.example/b";
const PAGE_C: &str = "https://pages.example/c";
const PAGE_D: &str = "https://pages.example/d";

/// Pages, searches and a tool that may write, each taking as long as the
/// test says, with a log of when each started and ended.
#[derive(Default)]
struct Web {
    delays: HashMap<String, Duration>,
    /// Characters of text on every page.
    page_chars: usize,
    /// No call ever finishes.
    hang: bool,
    in_flight: AtomicUsize,
    most_in_flight: AtomicUsize,
    log: Mutex<Vec<String>>,
}

impl Web {
    fn with_delays(delays: &[(&str, u64)]) -> Arc<Self> {
        Arc::new(Self {
            delays: delays
                .iter()
                .map(|(key, ms)| ((*key).to_string(), Duration::from_millis(*ms)))
                .collect(),
            page_chars: 400,
            ..Self::default()
        })
    }

    fn with_pages_of(page_chars: usize) -> Arc<Self> {
        Arc::new(Self {
            page_chars,
            ..Self::default()
        })
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }
}

/// What a call is called in the log: the page, the query, or the tool.
fn subject(call: &FunctionCall) -> String {
    call.arguments
        .get("url")
        .or_else(|| call.arguments.get("query"))
        .and_then(Value::as_str)
        .map_or_else(|| call.name.clone(), str::to_string)
}

#[async_trait::async_trait]
impl ChatTools for Web {
    fn list_tools(&self) -> Vec<lattice_core::application::contracts::tools::ToolDefinition> {
        Vec::new()
    }
    async fn execute(&self, call: FunctionCall) -> Result<FunctionResult> {
        let subject = subject(&call);
        self.log.lock().unwrap().push(format!("start {subject}"));
        let now = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.most_in_flight.fetch_max(now, Ordering::SeqCst);
        if self.hang {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(self.delays.get(&subject).copied().unwrap_or_default()).await;
        self.in_flight.fetch_sub(1, Ordering::SeqCst);
        self.log.lock().unwrap().push(format!("end {subject}"));
        let data = match call.name.as_str() {
            "fetch_url_content" => {
                let content = format!("Text of {subject}. ")
                    .repeat(self.page_chars / 20 + 1)
                    .chars()
                    .take(self.page_chars)
                    .collect::<String>();
                json!({
                    "url": subject,
                    "title": format!("Page {subject}"),
                    "content": content,
                    "content_truncated": false,
                    "word_count": content.split_whitespace().count(),
                    "fetch_time_ms": 1.0,
                })
            }
            "web_search" => json!({
                "results": [{
                    "title": "Page A",
                    "url": PAGE_A,
                    "snippet": format!("What the web says about {subject}."),
                }],
                "query": subject,
                "result_count": 1,
            }),
            _ => json!({ "saved": true }),
        };
        Ok(FunctionResult::success(data))
    }
}

struct Run {
    outcome: Result<ToolLoopOutcome>,
    sources: Vec<SourceDto>,
    steps: Vec<TurnStepDto>,
    /// Everything the loop sent the window.
    events: Vec<ChatStreamEventDto>,
}

async fn run(
    model: &Arc<Model>,
    web: &Arc<Web>,
    tools: &[ToolDefinition],
    input_budget: usize,
    rounds: usize,
    request_id: &str,
) -> Run {
    let runtime = FakeRuntime {
        tools: Some(web.clone()),
        ..FakeRuntime::default()
    };
    run_on(runtime, model, tools, input_budget, rounds, request_id).await
}

async fn run_on(
    runtime: FakeRuntime,
    model: &Arc<Model>,
    tools: &[ToolDefinition],
    input_budget: usize,
    rounds: usize,
    request_id: &str,
) -> Run {
    let message = "When did the bridge open?";
    let turn = Turn {
        message,
        sources: Vec::new(),
        time_budget: TURN_TIME,
        source: None,
    };
    run_turn(
        runtime,
        model,
        tools,
        input_budget,
        rounds,
        request_id,
        turn,
    )
    .await
}

/// The turn's message, the numbered sources it shows, and its deadline.
struct Turn<'a> {
    message: &'a str,
    sources: Vec<SourceDto>,
    time_budget: Duration,
    /// What the conversation reads beside the chat.
    source: Option<crate::conversation::chat::TurnSource>,
}

/// Gives the turn's scope the numbers its sources are labelled with, so a reply citing `[s7]` names one.
fn number_as_labelled(
    names: &lattice_core::application::services::model_contract::kept::TurnNames,
    sources: &[SourceDto],
) {
    let Some(template) = sources.first() else {
        return;
    };
    let top = sources
        .iter()
        .filter_map(|source| source.citation_id)
        .max()
        .unwrap_or(0);
    let mut ordered: Vec<SourceDto> = (1..=top)
        .map(|number| {
            sources
                .iter()
                .find(|source| source.citation_id == Some(number))
                .cloned()
                .unwrap_or_else(|| {
                    let mut filler = template.clone();
                    filler.document_id = format!("filler-{number}");
                    filler.chunk_id = format!("filler-{number}");
                    filler
                })
        })
        .collect();
    crate::conversation::chat::retrieval::source_names::name_sources(names, &mut ordered).unwrap();
}

/// Time enough that no test here meets the deadline unless it means to.
const TURN_TIME: Duration = Duration::from_secs(60);

async fn run_turn(
    runtime: FakeRuntime,
    model: &Arc<Model>,
    tools: &[ToolDefinition],
    input_budget: usize,
    rounds: usize,
    request_id: &str,
    turn: Turn<'_>,
) -> Run {
    let conv_service: Arc<dyn ConversationServiceTrait> = runtime.conversations.clone();
    let llm: Arc<dyn LLMPort> = model.clone();
    let events: Arc<Mutex<Vec<ChatStreamEventDto>>> = Arc::default();
    let captured = Arc::clone(&events);
    let sink: ChatEventSink = Arc::new(move |event| {
        captured.lock().unwrap().push(event);
        Ok(())
    });
    let recorder = TurnRecorder::silent(CONVERSATION, request_id);
    let settings = ToolOutputSettingsDto {
        // The citable passage each page adds is this long; kept short so a
        // test's window arithmetic is about the pages.
        excerpt_chars: 300,
        ..ToolOutputSettingsDto::default()
    };
    let names =
        Arc::new(lattice_core::application::services::model_contract::kept::TurnNames::unstored());
    number_as_labelled(&names, &turn.sources);
    let mut sources = turn.sources;
    let mut trace = None;
    let source = turn.source;
    let outcome = run_agentic_tool_loop(
        &runtime,
        ChatTurn {
            conv_service: &conv_service,
            conversation_id: CONVERSATION,
            request_id,
            message: "When did the bridge open?",
            standalone_question: None,
            llm: &llm,
            highlight_terms: &[],
            focus: &FocusScope::default(),
            tangent_focus: None,
            recorder: &recorder,
            names: &names,
        },
        &sink,
        LoopRequest {
            input: vec![
                CompletionInput::Message {
                    role: "system".into(),
                    content: "Answer from sources.".into(),
                },
                CompletionInput::Message {
                    role: "user".into(),
                    content: turn.message.into(),
                },
            ],
            tools: Some(tools),
            max_output_tokens: 512,
            input_budget,
            time_budget: turn.time_budget,
            max_tool_rounds: rounds,
            research: None,
        },
        &settings,
        &mut sources,
        &mut trace,
        FetchMemory::default(),
        source.as_ref(),
    )
    .await;
    let events = events.lock().unwrap().clone();
    Run {
        outcome,
        sources,
        steps: recorder.steps(),
        events,
    }
}

/// Room for whole pages: nothing here is about the window.
const ROOMY: usize = 30_000;

fn json_of(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).unwrap()
}

fn result_ids(request: &CompletionRequest) -> Vec<&str> {
    request
        .input()
        .iter()
        .filter_map(|item| match item {
            CompletionInput::ToolResult { id, .. } => Some(id.as_str()),
            _ => None,
        })
        .collect()
}

fn results_mentioning<'r>(request: &'r CompletionRequest, text: &str) -> Vec<&'r str> {
    request
        .input()
        .iter()
        .filter_map(|item| match item {
            CompletionInput::ToolResult { output, .. } if output.contains(text) => {
                Some(output.as_str())
            }
            _ => None,
        })
        .collect()
}

/// A source whose search returns citable passages and whose note tool returns
/// plain text, as a course's tools do.
#[derive(Debug)]
struct Course;

fn course_passage(chunk: &str, content: &str) -> Value {
    json!({
        "label": format!("Ranking › Fusion › Notes ({chunk})"),
        "source": {
            "documentId": "course:version-1",
            "chunkId": chunk,
            "content": content,
            "score": 1.0,
            "fileName": "Notes",
            "filePath": "",
            "mimeType": "text/plain",
            "category": "Course source",
            "fileSizeBytes": 0,
            "modifiedAt": "",
        },
    })
}

#[async_trait::async_trait]
impl lattice_core::application::ports::turn_source::TurnSourcePort for Course {
    fn policy(&self) -> lattice_core::application::ports::turn_source::TurnSourcePolicy {
        unreachable!("not asked")
    }
    fn owns_tool(&self, tool: &str) -> bool {
        matches!(tool, "search_course" | "save_note" | "list_course")
    }
    fn reads_only(&self, tool: &str) -> bool {
        tool == "search_course"
    }
    fn activity_label(&self, tool: &str, _arguments: &Value) -> String {
        tool.into()
    }
    fn add_tools(&self, _tools: &mut Vec<ToolDefinition>) {}
    async fn context_block(&self, _: usize, _: bool, _: Option<&str>) -> Result<String> {
        Ok(String::new())
    }
    async fn execute_tool(&self, call: FunctionCall, _max_chars: usize) -> Result<FunctionResult> {
        Ok(FunctionResult::success(match call.name.as_str() {
            "search_course" => json!({
                "passages": [
                    course_passage("known", "Fusion sums reciprocal ranks."),
                    course_passage(call.arguments["chunk"].as_str().unwrap(), "A larger k flattens them."),
                ],
                "note": null,
            }),
            // Neither text nor passages: no source result.
            "list_course" => json!({ "lessons": ["Fusion", "Ranking"] }),
            _ => json!("Saved."),
        }))
    }
}

/// A course's passages join the turn's numbered sources: each is shown under
/// its number, a repeat keeps it, and the answer's list holds them all, so the
/// chat's citation checks read them. Text a tool returns stays text.
#[tokio::test]
async fn a_source_s_passages_take_the_turn_s_numbers() {
    let model = Model::new([
        calls(&[("first", "search_course", json!({ "chunk": "one" }))]),
        calls(&[("second", "search_course", json!({ "chunk": "two" }))]),
        calls(&[("third", "save_note", json!({}))]),
        CompletionResponse::from_text("Fusion sums ranks [s2]; k flattens them [s4]."),
    ]);
    let library = serde_json::from_value::<SourceDto>(json!({
        "documentId": "doc-1",
        "chunkId": "library",
        "content": "A passage from the library.",
        "score": 1.0,
        "fileName": "Library.md",
        "filePath": "/vault/Library.md",
        "mimeType": "text/markdown",
        "category": "Markdown",
        "fileSizeBytes": 0,
        "modifiedAt": "",
        "citationId": 1,
    }))
    .unwrap();
    let turn = Turn {
        message: "How does fusion work?",
        sources: vec![library],
        time_budget: TURN_TIME,
        source: Some(Arc::new(Course)),
    };

    let run = run_turn(
        FakeRuntime::default(),
        &model,
        &[tool("search_course"), tool("save_note")],
        ROOMY,
        5,
        "course-passages",
        turn,
    )
    .await;

    assert!(run.outcome.is_ok());
    let numbers: Vec<(&str, Option<u32>)> = run
        .sources
        .iter()
        .map(|source| (source.chunk_id.as_str(), source.citation_id))
        .collect();
    assert_eq!(
        numbers,
        [
            ("library", Some(1)),
            ("known", Some(2)),
            ("one", Some(3)),
            ("two", Some(4)),
        ]
    );
    let requests = model.requests();
    let first = last_text(&requests[1]);
    assert!(
        first.contains("[s2] Ranking › Fusion › Notes (known)\nFusion sums reciprocal ranks."),
        "{first}"
    );
    assert!(first.contains("[s3] Ranking"), "{first}");
    assert!(!first.contains("Citable passage"), "{first}");
    let second = last_text(&requests[2]);
    assert!(
        second.contains("[s2] Ranking"),
        "the repeat keeps it: {second}"
    );
    assert!(second.contains("[s4] Ranking"), "{second}");
    assert!(last_text(&requests[3]).contains("Saved."));
}

/// A turn source's tool returns text or passages, decoded once for the
/// sources it adds and the text the model reads. Data that is neither fails
/// the turn rather than reaching the model as JSON.
#[tokio::test]
async fn a_source_result_that_is_neither_text_nor_passages_fails_the_turn() {
    let model = Model::new([
        calls(&[("first", "list_course", json!({}))]),
        CompletionResponse::from_text("Fusion and ranking."),
    ]);
    let turn = Turn {
        message: "What does the course hold?",
        sources: Vec::new(),
        time_budget: TURN_TIME,
        source: Some(Arc::new(Course)),
    };

    let run = run_turn(
        FakeRuntime::default(),
        &model,
        &[tool("list_course")],
        ROOMY,
        5,
        "course-neither",
        turn,
    )
    .await;

    let error = run.outcome.unwrap_err();
    assert!(
        error.to_string().contains("neither text nor passages"),
        "{error}"
    );
    assert_eq!(model.requests().len(), 1);
    let step = run
        .steps
        .iter()
        .find(|step| step.kind == TurnStepKind::Tool)
        .expect("the tool's step was recorded");
    assert_eq!(
        step.state,
        TurnStepState::Failed,
        "the tool's step ends with the turn's failure, not as done"
    );
}

#[tokio::test]
async fn the_last_round_keeps_the_tools_and_forbids_calling_them() {
    let model = Model::new([
        search("s1", "bridge opening"),
        CompletionResponse::from_text("It opened in 1932 [1]."),
    ]);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("web_search")],
        ROOMY,
        2,
        "last-round-keeps-tools",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1932 [1].");
    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].tool_choice(), None);
    assert_eq!(requests[1].tool_choice(), Some(ToolChoice::None));
    // The same tools, so the prompt the server has cached is still a prefix
    // of this one.
    assert_eq!(json_of(&requests[1].tools()), json_of(&requests[0].tools()));
    let earlier = json_of(&requests[0].input());
    let later = json_of(&requests[1].input());
    assert_eq!(
        later.as_array().unwrap()[..earlier.as_array().unwrap().len()],
        earlier.as_array().unwrap()[..]
    );
    assert!(last_text(&requests[1]).ends_with(OUT_OF_ROUNDS_INSTRUCTION));
    // Said at the end of the last result, not as a message of its own.
    assert!(matches!(
        requests[1].input().last(),
        Some(CompletionInput::ToolResult { .. })
    ));
    // Thinking is off unless the user turns it on.
    assert!(requests
        .iter()
        .all(|request| request.thinking == ThinkingMode::Off));
}

/// A thinking answer gets no tools for models that do not advertise
/// interleaved tool thinking (e.g. Qwen 3.5 per `track-a.md`): with calls
/// forbidden, such a thinking model writes its call as text.
#[tokio::test]
async fn a_thinking_answer_is_asked_for_without_tools() {
    let model = Model::new([
        search("s1", "bridge opening"),
        CompletionResponse::from_text("It opened in 1932 [1]."),
    ]);
    let web = Web::with_delays(&[]);
    let runtime = FakeRuntime {
        tools: Some(web.clone()),
        answer_thinking: true,
        ..FakeRuntime::default()
    };
    let run = run_on(
        runtime,
        &model,
        &[tool("web_search")],
        ROOMY,
        2,
        "thinking-answer",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1932 [1].");
    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].thinking, ThinkingMode::Off, "a tool round");
    assert!(requests[1].tools().is_empty());
    assert_eq!(requests[1].tool_choice(), None);
    assert_eq!(requests[1].thinking, ThinkingMode::On);
    assert!(last_text(&requests[1]).ends_with(OUT_OF_ROUNDS_INSTRUCTION));
}

#[tokio::test]
async fn a_last_round_of_calls_is_asked_again_without_tools() {
    let model = Model::new([
        search("s1", "bridge opening"),
        search("s2", "bridge opening date"),
        CompletionResponse::from_text("It opened in 1932 [1]."),
    ]);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("web_search")],
        ROOMY,
        2,
        "last-round-retry",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1932 [1].");
    let requests = model.requests();
    assert_eq!(requests.len(), 3);
    let retry = &requests[2];
    assert!(retry.tools().is_empty(), "no tools at all on the retry");
    assert_eq!(retry.tool_choice(), None);
    // The calls it was not allowed to make are not replayed, and the firmer
    // instruction takes the first one's place.
    assert_eq!(retry.input().len(), requests[1].input().len());
    assert!(!last_text(retry).contains(OUT_OF_ROUNDS_INSTRUCTION));
    assert!(last_text(retry).contains("Do not call any tools"));
    assert_eq!(web.log().len(), 2, "the last round's call never ran");
    assert!(run
        .steps
        .iter()
        .any(|step| step.label == "Asking again for the answer"));
}

/// Qwen 3.5 with thinking on writes the forbidden call into its text.
#[tokio::test]
async fn a_call_written_as_json_in_the_last_round_is_asked_again() {
    let model = Model::new([
        search("s1", "bridge opening"),
        CompletionResponse::from_text(
            r#"{"name": "web_search", "arguments": {"query": "bridge opening date"}}"#,
        ),
        CompletionResponse::from_text("It opened in 1932 [1]."),
    ]);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("web_search")],
        ROOMY,
        2,
        "last-round-json-call",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1932 [1].");
    assert_eq!(model.requests().len(), 3);
    assert!(model.requests()[2].tools().is_empty());
}

/// llama.cpp issue #30118: Qwen3.6 left out the `<tool_call>` opener, and
/// the server returned the call as the reply's text with no calls. The call
/// runs, it never reaches the bubble, and the turn goes on to its answer.
#[tokio::test]
async fn a_call_written_as_text_in_a_round_that_may_call_is_run() {
    let written = "Let me check.\n<function=web_search>\n<parameter=query>\nBrooklyn Bridge opening year date\n</parameter>\n</function>\n</tool_call>";
    let model = Model::new([
        CompletionResponse::from_text(written),
        CompletionResponse::from_text("It opened in 1883 [1]."),
    ]);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("web_search")],
        ROOMY,
        3,
        "written-call-runs",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1883 [1].");
    assert_eq!(
        web.log(),
        [
            "start Brooklyn Bridge opening year date",
            "end Brooklyn Bridge opening year date"
        ]
    );
    // The next round reads the call as a call, answered by its result, after
    // the text the model wrote before it.
    let requests = model.requests();
    assert_eq!(requests.len(), 2);
    let input = requests[1].input();
    let call_at = input
        .iter()
        .position(|item| {
            matches!(item, CompletionInput::ToolCall { name, arguments, .. }
                if name == "web_search"
                    && *arguments == json!({"query": "Brooklyn Bridge opening year date"}))
        })
        .expect("the written call is replayed as a call");
    assert!(matches!(
        &input[call_at - 1],
        CompletionInput::Message { role, content } if role == "assistant" && content == "Let me check."
    ));
    let CompletionInput::ToolCall { id, .. } = &input[call_at] else {
        unreachable!()
    };
    assert_eq!(result_ids(&requests[1]), [id.as_str()]);
    let streamed: String = run
        .events
        .iter()
        .filter_map(|event| event.content.as_deref())
        .collect();
    assert!(!streamed.contains("<function="), "{streamed}");
    assert!(streamed.contains("Let me check."), "{streamed}");
}

/// One retry. A retry that only calls again ends the turn with the note in
/// place of an answer, not an error: the turn keeps what it gathered and
/// can be continued.
#[tokio::test]
async fn a_retry_that_calls_again_ends_with_the_note_and_keeps_its_sources() {
    let model = Model::new([
        search("s1", "bridge opening"),
        search("s2", "again"),
        search("s3", "and again"),
        CompletionResponse::from_text("never asked for"),
    ]);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("web_search")],
        ROOMY,
        2,
        "last-round-retry-fails",
    )
    .await;

    assert_eq!(
        run.outcome.unwrap().response,
        OUT_OF_ROUNDS_NOTE.trim_start()
    );
    assert_eq!(model.requests().len(), 3, "one retry, no more");
    assert_eq!(web.log().len(), 2, "the first round's search ran");
}

#[tokio::test]
async fn reads_in_one_round_run_together_and_come_back_in_call_order() {
    // The first call is the slowest, so they finish in reverse.
    let web = Web::with_delays(&[(PAGE_A, 300), (PAGE_B, 200), (PAGE_C, 100)]);
    let model = Model::new([
        reads(&[PAGE_A, PAGE_B, PAGE_C]),
        CompletionResponse::from_text("All three agree."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ROOMY,
        3,
        "concurrent-reads",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "All three agree.");
    assert_eq!(web.most_in_flight.load(Ordering::SeqCst), 3);
    let log = web.log();
    let ends: Vec<_> = log.iter().filter(|line| line.starts_with("end")).collect();
    assert_eq!(
        ends,
        [
            &format!("end {PAGE_C}"),
            &format!("end {PAGE_B}"),
            &format!("end {PAGE_A}")
        ]
    );
    let answer_round = &model.requests()[1];
    assert_eq!(
        result_ids(answer_round),
        [
            format!("read-0-{PAGE_A}"),
            format!("read-1-{PAGE_B}"),
            format!("read-2-{PAGE_C}")
        ]
    );
    for (index, page) in [PAGE_A, PAGE_B, PAGE_C].iter().enumerate() {
        let CompletionInput::ToolResult { output, .. } = answer_round
            .input()
            .iter()
            .filter(|item| matches!(item, CompletionInput::ToolResult { .. }))
            .nth(index)
            .unwrap()
        else {
            unreachable!()
        };
        assert!(output.contains(&format!("Text of {page}.")), "{output}");
    }
}

#[tokio::test]
async fn no_more_than_four_calls_are_in_flight_at_once() {
    let pages: Vec<String> = (0..6)
        .map(|n| format!("https://pages.example/{n}"))
        .collect();
    let delays: Vec<(&str, u64)> = pages.iter().map(|page| (page.as_str(), 50)).collect();
    let web = Web::with_delays(&delays);
    let model = Model::new([
        reads(&pages.iter().map(String::as_str).collect::<Vec<_>>()),
        CompletionResponse::from_text("Done."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ROOMY,
        3,
        "four-at-once",
    )
    .await;

    assert!(run.outcome.is_ok());
    assert_eq!(web.most_in_flight.load(Ordering::SeqCst), 4);
    assert_eq!(result_ids(&model.requests()[1]).len(), 6);
}

#[tokio::test]
async fn a_tool_that_may_write_runs_alone_and_in_order() {
    let web = Web::with_delays(&[(PAGE_A, 100), ("capture_into_journal", 50), (PAGE_B, 10)]);
    let model = Model::new([
        calls(&[
            ("c1", "fetch_url_content", json!({ "url": PAGE_A })),
            ("c2", "capture_into_journal", json!({})),
            ("c3", "fetch_url_content", json!({ "url": PAGE_B })),
        ]),
        CompletionResponse::from_text("Saved."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content"), tool("capture_into_journal")],
        ROOMY,
        3,
        "writes-run-alone",
    )
    .await;

    assert!(run.outcome.is_ok());
    assert_eq!(
        web.log(),
        [
            format!("start {PAGE_A}"),
            format!("end {PAGE_A}"),
            "start capture_into_journal".to_string(),
            "end capture_into_journal".to_string(),
            format!("start {PAGE_B}"),
            format!("end {PAGE_B}"),
        ]
    );
    assert_eq!(web.most_in_flight.load(Ordering::SeqCst), 1);
    assert_eq!(result_ids(&model.requests()[1]), ["c1", "c2", "c3"]);
}

#[tokio::test]
async fn stop_ends_a_round_of_reads_without_waiting_for_them() {
    let request_id = "concurrent-reads-stopped";
    let web = Arc::new(Web {
        hang: true,
        ..Web::default()
    });
    let runtime = FakeRuntime {
        tools: Some(web.clone()),
        ..FakeRuntime::default()
    };
    let turns = Arc::clone(&runtime.turn_cancellation);
    assert!(turns.begin_turn_within(request_id, CONVERSATION, None));
    let model = Model::new([reads(&[PAGE_A, PAGE_B, PAGE_C])]);
    let tools = [tool("fetch_url_content")];
    let stop = async {
        while web.in_flight.load(Ordering::SeqCst) < 3 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(turns.request_cancel(CONVERSATION, Some(request_id)));
    };
    let (run, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(run_on(runtime, &model, &tools, ROOMY, 3, request_id), stop)
    })
    .await
    .expect("stop ends the round, not the time budget");
    turns.finish_turn(request_id);

    let error = run.outcome.expect_err("a stopped turn has no answer");
    assert!(cancellation::is_cancellation(&error), "{error}");
    let reads: Vec<_> = run
        .steps
        .iter()
        .filter(|step| step.kind == TurnStepKind::ReadPage)
        .collect();
    assert_eq!(reads.len(), 3);
    assert!(reads.iter().all(|step| step.state == TurnStepState::Failed));
}

/// A 4,000-token budget: 12,000 characters, about one page.
const ONE_PAGE_WINDOW: usize = 4_000;

/// A page read takes at most half of what is left, so two long pages fill
/// the window past its condensing share. Without condensing, the next round
/// would have little room left to read with.
#[tokio::test]
async fn a_turn_that_fills_its_window_condenses_and_keeps_reading() {
    let web = Web::with_pages_of(30_000);
    let model = Model::new([
        reads(&[PAGE_A]),
        reads(&[PAGE_B]),
        CompletionResponse::from_text("It opened in 1932 [1] and was widened in 1960 [2]."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ONE_PAGE_WINDOW,
        5,
        "condense-and-continue",
    )
    .await;

    assert_eq!(
        run.outcome.unwrap().response,
        "It opened in 1932 [1] and was widened in 1960 [2]."
    );
    let pages_read: Vec<_> = web
        .log()
        .into_iter()
        .filter(|line| line.starts_with("start"))
        .collect();
    assert_eq!(
        pages_read,
        [format!("start {PAGE_A}"), format!("start {PAGE_B}")]
    );
    let requests = model.requests();
    let kinds: Vec<_> = requests.iter().map(is_condense_request).collect();
    assert_eq!(kinds, [false, false, true, false]);
    // The round after condensing is an ordinary one: tools callable, no
    // instruction to stop, and the notes in place of page A's text.
    let after = &requests[3];
    assert_eq!(after.tool_choice(), None);
    assert!(!last_text(after).contains(OUT_OF_ROUNDS_INSTRUCTION));
    assert!(!last_text(after).contains(WINDOW_FULL_INSTRUCTION));
    assert!(last_text(after).starts_with(NOTES_HEADER));
    assert!(results_mentioning(after, &format!("Text of {PAGE_A}")).is_empty());
    assert!(run.steps.iter().any(
        |step| step.label == "Condensing what it has read" && step.state == TurnStepState::Done
    ));
}

/// The sources, their numbers and the step cards live outside the
/// transcript, so an answer written after condensing cites as one written
/// before it.
#[tokio::test]
async fn citations_from_before_condensing_still_resolve() {
    let web = Web::with_pages_of(30_000);
    let model = Model::new([
        reads(&[PAGE_A]),
        reads(&[PAGE_B]),
        CompletionResponse::from_text("It opened in 1932 [s1]."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ONE_PAGE_WINDOW,
        5,
        "condense-citations",
    )
    .await;

    assert!(run.outcome.is_ok());
    let cited = run
        .sources
        .iter()
        .find(|source| source.citation_id == Some(1))
        .expect("[s1] still has a source");
    assert_eq!(cited.path.as_deref(), Some(PAGE_A));
    // The model was shown the name it has to keep.
    let requests = model.requests();
    let condense = requests
        .iter()
        .find(|request| is_condense_request(request))
        .expect("the window filled and was condensed");
    assert!(shown_in(condense).contains("Citable passage [s1]"));
    // The research deck's card for page A still links to it.
    assert!(run
        .steps
        .iter()
        .any(|step| step.kind == TurnStepKind::ReadPage
            && step.state == TurnStepState::Done
            && step.links.iter().any(|link| link.url == PAGE_A)));
}

/// Told "it is in your context above" after the text was condensed away, the
/// model would have nothing to read.
#[tokio::test]
async fn a_page_condensed_away_is_read_again_when_asked_for() {
    let web = Web::with_pages_of(30_000);
    let model = Model::new([
        reads(&[PAGE_A]),
        reads(&[PAGE_B]),
        reads(&[PAGE_A]),
        CompletionResponse::from_text("It opened in 1932 [1]."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ONE_PAGE_WINDOW,
        5,
        "condensed-page-reread",
    )
    .await;

    assert!(run.outcome.is_ok());
    let reads = web
        .log()
        .iter()
        .filter(|line| *line == &format!("start {PAGE_A}"))
        .count();
    assert_eq!(reads, 2);
}

/// Notes that save nothing are refused, and the full-window ending is still
/// there behind them. Rounds are left over, so the window is what ends it.
#[tokio::test]
async fn when_condensing_saves_nothing_a_full_window_still_ends_the_research() {
    let web = Web::with_pages_of(30_000);
    let model = Model::keeping_everything([
        // Each read takes half of what is left, at least the floor, so
        // the window fills on the fourth.
        reads(&[PAGE_A]),
        reads(&[PAGE_B]),
        reads(&[PAGE_C]),
        reads(&[PAGE_D]),
        CompletionResponse::from_text("It opened in 1932 [1]."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ONE_PAGE_WINDOW,
        10,
        "condense-refused",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1932 [1].");
    let requests = model.requests();
    assert!(requests.iter().any(is_condense_request));
    let last = requests.last().unwrap();
    // The model is told the window is full, not that its rounds ran out.
    assert!(last_text(last).ends_with(WINDOW_FULL_INSTRUCTION));
    assert!(!last_text(last).contains(OUT_OF_ROUNDS_INSTRUCTION));
    assert!(!results_mentioning(last, &format!("Text of {PAGE_A}")).is_empty());
}

/// An answer cut at a call it wrote in a full window says the window stopped
/// it, not a tool limit it never reached.
#[tokio::test]
async fn an_answer_cut_short_by_a_full_window_names_the_window() {
    let web = Web::with_pages_of(30_000);
    let model = Model::keeping_everything([
        reads(&[PAGE_A]),
        reads(&[PAGE_B]),
        reads(&[PAGE_C]),
        reads(&[PAGE_D]),
        CompletionResponse::from_text(
            "It opened in 1932 [1].\n<tool_call>\n<function=fetch_url_content>",
        ),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        ONE_PAGE_WINDOW,
        10,
        "window-full-note",
    )
    .await;

    assert_eq!(
        run.outcome.unwrap().response,
        format!("It opened in 1932 [1].{WINDOW_FULL_NOTE}")
    );
}

/// Once research-notes condensation has spent its per-turn budget, discrete-
/// watermark observation masking takes over as fallback, collapsing aged tool
/// results beyond the newest 2 rounds so long turns avoid `WindowFull`.
#[tokio::test]
async fn observation_masking_takes_over_after_condensation_budget_is_exhausted() {
    let web = Web::with_pages_of(30_000);
    let model = Model::new([
        reads(&[PAGE_A]),
        reads(&[PAGE_B]),
        // Condense #1 runs before round 2.
        reads(&[PAGE_C]),
        reads(&[PAGE_D]),
        // Condense #2 runs before round 4 (budget exhausted).
        reads(&[PAGE_A]),
        reads(&[PAGE_B]),
        reads(&[PAGE_C]),
        // Fallback ObservationMasker collapses round 4's PAGE_A before round 7.
        CompletionResponse::from_text("It opened in 1932 [1]."),
    ]);
    let run = run(
        &model,
        &web,
        &[tool("fetch_url_content")],
        2_500,
        12,
        "observation-masking-fallback",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1932 [1].");
    let requests = model.requests();
    let condense_count = requests
        .iter()
        .filter(|req| is_condense_request(req))
        .count();
    assert_eq!(
        condense_count, 2,
        "condensation runs first up to its budget"
    );
    let last = requests.last().unwrap();
    assert!(!last_text(last).contains(WINDOW_FULL_INSTRUCTION));
    assert!(!last_text(last).contains(OUT_OF_ROUNDS_INSTRUCTION));
    assert!(
        !results_mentioning(last, "[Masked earlier result of fetch_url_content").is_empty(),
        "aged results after condensation exhaustion should be masked into compact stubs"
    );
    assert!(
        !results_mentioning(last, &format!("Text of {PAGE_C}")).is_empty(),
        "the newest round stays verbatim"
    );
}

/// `find_image` runs in the turn, not through the tool registry: what it
/// stored goes to the window at once, its step names the page the picture
/// came from, and that page becomes a web source the caption can cite. The
/// model is shown the line to paste, not a citation number for it.
#[tokio::test]
async fn find_image_streams_its_pictures_and_cites_their_page() {
    use crate::conversation::chat::test_runtime::{
        test_picture, FakeChatImages, TEST_PICTURE_PAGE,
    };
    use crate::conversation::chat::turn_record::TurnStepKind;

    let web = Web::with_delays(&[]);
    let images = FakeChatImages::with(vec![test_picture("img-1")]);
    let runtime = FakeRuntime {
        tools: Some(web.clone()),
        images: images.clone(),
        ..FakeRuntime::default()
    };
    let model = Model::new([
        calls(&[("pic", "find_image", json!({ "query": "Saturn V launch" }))]),
        CompletionResponse::from_text("It flew in 1969.\n\n[i1]"),
    ]);
    let run = run_on(runtime, &model, &[tool("find_image")], ROOMY, 3, "pictures").await;

    assert!(run.outcome.is_ok(), "{:?}", run.outcome.err());
    assert_eq!(images.calls(), ["find Saturn V launch"]);
    assert!(
        web.log().is_empty(),
        "find_image never reaches the registry"
    );
    let streamed: Vec<_> = run
        .events
        .iter()
        .filter_map(|event| event.images.clone())
        .flatten()
        .collect();
    assert_eq!(streamed, [test_picture("img-1")]);

    let step = run
        .steps
        .iter()
        .find(|step| step.kind == TurnStepKind::FindImage)
        .expect("a find_image step");
    assert_eq!(step.state, TurnStepState::Done);
    assert_eq!(step.label, "Finding a picture of \"Saturn V launch\"");
    assert_eq!(
        step.result.as_deref(),
        Some("1 picture from Wikimedia Commons")
    );
    assert_eq!(step.links[0].url, TEST_PICTURE_PAGE);

    let page = run
        .sources
        .iter()
        .find(|source| source.document_id == format!("web:{TEST_PICTURE_PAGE}"))
        .expect("the picture's page is a source");
    assert_eq!(page.category, "Web image");
    assert!(page.citation_id.is_some());

    let answered = &model.requests()[1];
    let result = results_mentioning(answered, "[i1] Saturn V lifting off");
    assert_eq!(result.len(), 1);
    assert!(!result[0].contains("Citable passage"), "{}", result[0]);
    assert!(!result[0].contains("img-"), "{}", result[0]);

    let image_line = "![Saturn V lifting off](img-1)";
    let response = &run.outcome.as_ref().unwrap().response;
    assert_eq!(response, &format!("It flew in 1969.\n\n{image_line}"));
    let streamed_text: String = run
        .events
        .iter()
        .filter_map(|event| event.content.clone())
        .collect();
    assert!(streamed_text.contains(image_line), "{streamed_text}");
    assert!(!streamed_text.contains("[i1]"), "{streamed_text}");
    assert!(run.events.iter().all(|event| event.reference.is_none()));
}

async fn answer_after_a_picture(reply: &'static str) -> Run {
    use crate::conversation::chat::test_runtime::{test_picture, FakeChatImages};

    let runtime = FakeRuntime {
        tools: Some(Web::with_delays(&[])),
        images: FakeChatImages::with(vec![test_picture("img-1")]),
        ..FakeRuntime::default()
    };
    let model = Model::new([
        calls(&[("pic", "find_image", json!({ "query": "Saturn V launch" }))]),
        CompletionResponse::from_text(reply),
    ]);
    run_on(runtime, &model, &[tool("find_image")], ROOMY, 3, "pictures").await
}

#[tokio::test]
async fn a_picture_name_inside_a_sentence_stays_text() {
    let run = answer_after_a_picture("See [i1] for the launch.").await;
    assert_eq!(
        run.outcome.as_ref().unwrap().response,
        "See [i1] for the launch."
    );
}

#[tokio::test]
async fn a_picture_the_model_wrote_as_markdown_is_kept_as_written() {
    let run = answer_after_a_picture("Launch.\n\n![x](img-1)").await;
    assert_eq!(
        run.outcome.as_ref().unwrap().response,
        "Launch.\n\n![x](img-1)"
    );
}

/// A call to a tool the turn does not offer is answered with the tools it
/// does, so the next round can correct the call rather than guess again.
#[tokio::test]
async fn an_unknown_tool_is_answered_with_the_tools_there_are() {
    let model = Model::new([
        calls(&[("t1", "teleport", json!({"to": "the bridge"}))]),
        CompletionResponse::from_text("It opened in 1932."),
    ]);
    let web = Web::with_delays(&[]);
    let run = run(
        &model,
        &web,
        &[tool("web_search")],
        ROOMY,
        3,
        "unknown-tool",
    )
    .await;

    assert_eq!(run.outcome.unwrap().response, "It opened in 1932.");
    let requests = model.requests();
    let answered = results_mentioning(&requests[1], "There is no tool named \"teleport\"");
    assert_eq!(answered.len(), 1);
    assert!(answered[0].contains("web_search"), "{}", answered[0]);
    assert!(web.log().is_empty(), "nothing ran");
}

fn numbered_source(label: u32, content: &str) -> SourceDto {
    SourceDto {
        page_number: None,
        from_ocr: false,
        document_id: format!("d{label}"),
        chunk_id: format!("c{label}"),
        content: content.into(),
        score: 0.9,
        path: None,
        position: None,
        file_name: format!("d{label}.md"),
        file_path: format!("d{label}.md"),
        mime_type: "text/markdown".into(),
        category: "Text".into(),
        file_size_bytes: 0,
        modified_at: String::new(),
        excerpt: None,
        highlights: None,
        section: None,
        chunk_index: None,
        chunk_excerpts: None,
        citation_id: Some(label),
        web_snapshot: None,
    }
}

#[tokio::test]
async fn a_grounded_turn_answers_in_one_pass_without_a_reading_round() {
    let answer = "The bridge opened on 1932-05-01 [s2].";
    let model = Model::new([CompletionResponse::from_text(answer)]);
    let message = "Context:\n[s2] Document: d2.md\nContent: The bridge opened on 1932-05-01 to traffic.\n\nQuestion: When did the bridge open?";
    let turn = Turn {
        message,
        sources: vec![numbered_source(
            2,
            "The bridge opened on 1932-05-01 to traffic.",
        )],
        time_budget: TURN_TIME,
        source: None,
    };
    let run = run_turn(
        FakeRuntime::default(),
        &model,
        &[tool("search_documents")],
        ROOMY,
        5,
        "grounded-single-pass",
        turn,
    )
    .await;

    assert_eq!(model.requests().len(), 1);
    assert_eq!(run.outcome.expect("an answer").response, answer);
    let labels: Vec<&str> = run.steps.iter().map(|step| step.label.as_str()).collect();
    assert!(labels.contains(&"Thinking"), "{labels:?}");
    assert!(!labels.contains(&"Reading the passages"), "{labels:?}");
    assert!(!labels.contains(&"Adding what was left out"), "{labels:?}");
}

#[tokio::test]
async fn a_reply_with_nothing_in_it_is_asked_for_again() {
    let model = Model::new([
        CompletionResponse::from_text(""),
        CompletionResponse::from_text("The bridge opened in 1932."),
    ]);
    let run = run_on(
        FakeRuntime::default(),
        &model,
        &[tool("search_documents")],
        ROOMY,
        5,
        "retry-empty-reply",
    )
    .await;

    assert_eq!(
        run.outcome.expect("an answer").response,
        "The bridge opened in 1932."
    );
    assert_eq!(model.requests().len(), 2);
}

#[tokio::test]
async fn a_second_reply_with_nothing_in_it_ends_the_turn() {
    let model = Model::new([
        CompletionResponse::from_text(""),
        CompletionResponse::from_text(""),
        CompletionResponse::from_text("Never asked for."),
    ]);
    let run = run_on(
        FakeRuntime::default(),
        &model,
        &[tool("search_documents")],
        ROOMY,
        5,
        "second-empty-reply-errors",
    )
    .await;

    assert!(run.outcome.is_err());
    assert_eq!(model.requests().len(), 2);
}

fn stopped_by_safety_filter(text: &str) -> CompletionResponse {
    CompletionResponse {
        finish_reason: "refusal".into(),
        ..CompletionResponse::from_text(text)
    }
}

#[tokio::test]
async fn an_answer_a_safety_filter_stopped_says_so() {
    let model = Model::new([stopped_by_safety_filter("The roof was")]);
    let run = run_on(
        FakeRuntime::default(),
        &model,
        &[tool("search_documents")],
        ROOMY,
        5,
        "safety-filter-partial",
    )
    .await;

    let answer = run.outcome.expect("what came before the stop").response;
    assert!(answer.starts_with("The roof was"), "{answer}");
    assert!(answer.contains("safety filter"), "{answer}");
    assert_eq!(model.requests().len(), 1);
}

#[tokio::test]
async fn a_safety_filter_that_stops_two_empty_replies_says_so() {
    let model = Model::new([stopped_by_safety_filter(""), stopped_by_safety_filter("")]);
    let run = run_on(
        FakeRuntime::default(),
        &model,
        &[tool("search_documents")],
        ROOMY,
        5,
        "safety-filter-twice-empty",
    )
    .await;

    let error = run.outcome.expect_err("no answer").to_string();
    assert!(error.contains("safety filter"), "{error}");
    assert_eq!(model.requests().len(), 2);
}

#[path = "limit_loop_tests.rs"]
mod limit_loop_tests;

#[path = "repeat_loop_tests.rs"]
mod repeat_loop_tests;
