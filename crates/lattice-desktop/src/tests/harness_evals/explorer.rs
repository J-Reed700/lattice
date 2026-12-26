//! Shipped Explorer harness evaluation: drives the real `ExplorerTurn`,
//! `FOLDER_TEMPLATE`, `FOLDER_POLICY`, `read_file`/`search_files`/`list_directory`/
//! `find_files` tools, 7-stage `run_turn`, and `[fN:start-end]` file-reference
//! resolution against `evals/explorer/tasks-v1.json` and its corpus.

use crate::features::conversation::chat::test_runtime::{EmptyRecords, FakeRuntime};
use crate::features::conversation::chat::{run_eval_turn, ToolPreferences};
use crate::features::explorer::prompt::ExplorerTurn;
use async_trait::async_trait;
use lattice_core::application::contracts::tools::{FunctionCall, FunctionResult};
use lattice_core::application::ports::llm_port::{
    CompletionInput, CompletionRequest, CompletionResponse,
};
use lattice_core::application::ports::turn_source::{TurnSourcePolicy, TurnSourcePort};
use lattice_core::application::ports::{LLMPort, ToolDefinition};
use lattice_core::application::services::model_contract::kept::TurnNames;
use lattice_core::application::services::model_contract::reply::{self, Markers, Piece, Place};
use lattice_core::application::services::tool_handles::FolderFile;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::fs::scope::Scope;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

#[derive(Debug, Deserialize)]
struct ExplorerDataset {
    corpus: String,
    tasks: Vec<ExplorerTask>,
}

#[derive(Debug, Deserialize)]
struct ExplorerTask {
    id: String,
    category: String,
    question: String,
}

#[derive(Debug, Clone, Serialize)]
struct RecordedToolCall {
    tool: String,
    arguments: serde_json::Value,
}

#[derive(Debug, Serialize)]
struct ExplorerEvalRow {
    task_id: String,
    category: String,
    answer: String,
    raw_answer: String,
    tool_calls: Vec<RecordedToolCall>,
    elapsed_ms: u128,
}

/// Thin decorator around the real [`ExplorerTurn`] that delegates every call
/// unchanged while recording tool invocations for budget/stagnation grading.
#[derive(Debug)]
struct RecordingExplorerTurn {
    inner: ExplorerTurn,
    calls: Arc<Mutex<Vec<RecordedToolCall>>>,
}

#[async_trait]
impl TurnSourcePort for RecordingExplorerTurn {
    fn policy(&self) -> TurnSourcePolicy {
        self.inner.policy()
    }
    fn owns_tool(&self, tool: &str) -> bool {
        self.inner.owns_tool(tool)
    }
    fn reads_only(&self, tool: &str) -> bool {
        self.inner.reads_only(tool)
    }
    fn activity_label(&self, tool: &str, arguments: &serde_json::Value) -> String {
        self.inner.activity_label(tool, arguments)
    }
    fn add_tools(&self, tools: &mut Vec<ToolDefinition>) {
        self.inner.add_tools(tools);
    }
    async fn context_block(
        &self,
        max_chars: usize,
        tools_offered: bool,
        question: Option<&str>,
    ) -> Result<String> {
        self.inner
            .context_block(max_chars, tools_offered, question)
            .await
    }
    async fn execute_tool(&self, call: FunctionCall, max_chars: usize) -> Result<FunctionResult> {
        self.calls.lock().unwrap().push(RecordedToolCall {
            tool: call.name.clone(),
            arguments: call.arguments.clone(),
        });
        self.inner.execute_tool(call, max_chars).await
    }
    fn old_references(&self, reply: String) -> Result<String> {
        self.inner.old_references(reply)
    }
    fn reply_markers(&self, markers: Markers) -> Markers {
        self.inner.reply_markers(markers)
    }
}

/// Resolve Lattice's `[fN:start-end]` / `[fN:line]` / `[fN]` markers into
/// human-readable `path:start-end` citations using the conversation's `TurnNames`
/// (mirroring how the desktop UI renders clickable Explorer file references).
fn render_file_refs(reply_text: &str, names: &TurnNames) -> String {
    let pieces = names.with(|scope| {
        reply::split(
            scope,
            Markers::new().of_lines::<FolderFile>(Place::Inline),
            reply_text,
        )
    });
    let mut out = String::with_capacity(reply_text.len());
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::Reference(reference) => {
                if let Ok(path) = serde_json::from_value::<String>(reference.reference.clone()) {
                    match reference.lines {
                        Some(lines) if lines.first == lines.last => {
                            out.push_str(&format!("{path}:{}", lines.first));
                        }
                        Some(lines) => {
                            out.push_str(&format!("{path}:{}-{}", lines.first, lines.last));
                        }
                        None => out.push_str(&path),
                    }
                }
            }
        }
    }
    out
}

fn dataset_paths() -> (PathBuf, PathBuf) {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../evals/explorer");
    let dataset = base.join("tasks-v1.json");
    let parsed: ExplorerDataset =
        serde_json::from_str(&std::fs::read_to_string(&dataset).unwrap()).unwrap();
    let corpus = base.join(parsed.corpus);
    (dataset, corpus)
}

async fn run_explorer_task(
    llm: Arc<dyn LLMPort>,
    corpus: &std::path::Path,
    task: &ExplorerTask,
) -> Result<ExplorerEvalRow> {
    let started = std::time::Instant::now();
    let corpus_str = corpus
        .to_str()
        .ok_or_else(|| AppError::InvalidInput("Non-UTF-8 corpus path".into()))?;
    let scope = Scope::open(corpus_str)?;
    let calls: Arc<Mutex<Vec<RecordedToolCall>>> = Arc::default();
    let calls_ref = Arc::clone(&calls);

    let mut runtime = FakeRuntime::default();
    runtime.llm = Some(Arc::clone(&llm));
    runtime.router_llm = Some(Arc::clone(&llm));
    runtime.utility_llm = Some(Arc::clone(&llm));
    runtime.records = Some(Arc::new(EmptyRecords));
    runtime.allow_empty_context = true;
    runtime.turn_source_factory = Some(Arc::new(move |names: Arc<TurnNames>| {
        let inner = ExplorerTurn::with_index(scope.clone(), None, None, names);
        Arc::new(RecordingExplorerTurn {
            inner,
            calls: Arc::clone(&calls_ref),
        })
    }));
    runtime.answer_thinking = false;

    let response = run_eval_turn(
        &runtime,
        task.question.clone(),
        Some(ToolPreferences {
            knowledge_base: false,
            strict_sources: false,
            web_search: false,
            ..Default::default()
        }),
    )
    .await?;

    let turn_names = runtime.names.open(&response.conversation_id).await?;
    let rendered = render_file_refs(&response.message, &turn_names);
    let recorded = calls.lock().unwrap().clone();

    Ok(ExplorerEvalRow {
        task_id: task.id.clone(),
        category: task.category.clone(),
        answer: rendered,
        raw_answer: response.message,
        tool_calls: recorded,
        elapsed_ms: started.elapsed().as_millis(),
    })
}

struct ScriptedToolModel {
    replies: Mutex<VecDeque<CompletionResponse>>,
}

#[async_trait]
impl lattice_core::application::ports::CompletionPort for ScriptedToolModel {
    async fn complete(&self, _request: &CompletionRequest) -> Result<CompletionResponse> {
        let reply = self
            .replies
            .lock()
            .unwrap()
            .pop_front()
            .expect("scripted Explorer reply");
        Ok(reply)
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(true)
    }
}

impl lattice_core::application::ports::ModelCapabilities for ScriptedToolModel {
    fn model_name(&self) -> &str {
        "scripted-explorer"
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

impl lattice_core::application::ports::TokenCounting for ScriptedToolModel {}

impl lattice_core::application::ports::BackendTelemetry for ScriptedToolModel {}

impl lattice_core::application::ports::PromptCacheControl for ScriptedToolModel {}

#[tokio::test]
async fn explorer_production_harness_executes_real_tools_and_resolves_file_refs() -> Result<()> {
    let (dataset_path, corpus_dir) = dataset_paths();
    let dataset: ExplorerDataset = serde_json::from_str(&std::fs::read_to_string(&dataset_path)?)?;
    assert!(!dataset.tasks.is_empty());
    let task = dataset
        .tasks
        .iter()
        .find(|t| t.id == "exp-bug-01")
        .expect("exp-bug-01 present");

    let read_call = CompletionInput::ToolCall {
        id: "call-1".into(),
        name: "read_file".into(),
        arguments: serde_json::json!({
            "path": "src/billing/mod.rs",
            "start_line": 30,
            "end_line": 42
        }),
    };
    let model = Arc::new(ScriptedToolModel {
        replies: Mutex::new(VecDeque::from([
            CompletionResponse {
                tool_calls: vec![read_call.clone()],
                replay: vec![read_call],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            },
            CompletionResponse::from_text(
                "`is_overdue` uses `>=` instead of `>` against `due_day + grace_days` [f1:35-37].",
            ),
        ])),
    });

    let row = run_explorer_task(model, &corpus_dir, task).await?;
    assert_eq!(row.tool_calls.len(), 1);
    assert_eq!(row.tool_calls[0].tool, "read_file");
    assert!(
        row.raw_answer.contains("[f1:35-37]"),
        "Explorer reply should keep valid [f1:35-37] marker in raw output: {}",
        row.raw_answer
    );
    assert!(
        row.answer.contains("src/billing/mod.rs:35-37"),
        "TurnNames resolution should map [f1:35-37] back to src/billing/mod.rs:35-37: {}",
        row.answer
    );
    Ok(())
}

#[tokio::test]
#[ignore = "requires LATTICE_LLAMACPP_SETTINGS and LATTICE_EXPLORER_EVAL_OUT; makes real model requests"]
async fn live_explorer_eval() -> Result<()> {
    let out_path = std::env::var("LATTICE_EXPLORER_EVAL_OUT").map_err(|_| {
        AppError::InvalidConfig(
            "Set LATTICE_EXPLORER_EVAL_OUT to the JSONL output file path.".into(),
        )
    })?;
    let (dataset_path, corpus_dir) = dataset_paths();
    let dataset: ExplorerDataset = serde_json::from_str(&std::fs::read_to_string(&dataset_path)?)?;
    let llm = crate::tests::live_llama_cpp::live_model().await?;

    let mut lines = Vec::with_capacity(dataset.tasks.len());
    for (idx, task) in dataset.tasks.iter().enumerate() {
        let row = run_explorer_task(Arc::clone(&llm), &corpus_dir, task).await?;
        println!(
            "[{}/{}] {} ({}) tools={} {}ms",
            idx + 1,
            dataset.tasks.len(),
            row.task_id,
            row.category,
            row.tool_calls.len(),
            row.elapsed_ms
        );
        lines.push(serde_json::to_string(&row)?);
    }
    std::fs::write(&out_path, format!("{}\n", lines.join("\n")))?;
    Ok(())
}
