//! Full-turn vertical-slice integration tests for the real chat pipeline.
//!
//! Wires a local OpenAI-compatible + llama-server HTTP mock server (`wiremock`)
//! into a real `Container` backed by a real migrated SQLite database and real
//! document indexing via deterministic `/v1/embeddings` + `/tokenize` routes.
//! No real model weights or external network calls are used.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::Arc;

use lattice::features::conversation::branching_dto::{
    ForkConversationRequestDto, TruncateConversationAfterRequestDto,
};
use lattice::features::conversation::chat::headless::run_headless_turn;
use lattice::features::conversation::chat::{ChatEventSink, ChatStreamEventDto, ToolPreferences};
use lattice::features::conversation::dto::{
    CreateConversationRequestDto, GetConversationMessagesRequestDto,
};
use lattice::features::conversation::message_bookmark_dto::DeleteConversationMessageRequestDto;
use lattice::features::conversation::plugin_impl::{
    create_conversation_impl, create_conversation_tangent_impl, delete_conversation_message_impl,
    fork_conversation_impl, get_conversation_messages_impl, list_conversation_tangents_impl,
    truncate_conversation_after_impl,
};
use lattice::features::conversation::tangent_dto::CreateTangentRequestDto;
use lattice::features::embedding::llama_cpp::{
    EmbeddingHeader, EmbeddingLaunch, EmbeddingServerStarter,
};
use lattice::features::indexing::dto::{ChunkingStrategyDto, IndexFileRequestDto};
use lattice::features::model_management::commands_extra::set_active_embedding_model_impl;
use lattice::features::settings::repository::SettingsRepository;
use lattice::infrastructure::llama_server::RunningLlamaServer;
use lattice::infrastructure::setup::database::setup_database;
use lattice::Container;
use lattice_core::application::contracts::replies::ReplyPieceDto;
use lattice_core::application::contracts::settings::{LLMProvider, SettingsDto};
use lattice_core::application::ports::SettingsRepositoryPort;
use lattice_core::domain::models::downloaded::{DownloadedModel, ModelLocation};
use lattice_core::shared::ipc::ApiError;
use parking_lot::Mutex;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const CHAT_MODEL_ID: &str = "mock-chat-model";
const EMBED_MODEL_ID: &str = "mock-embed-model";
const EMBED_API_KEY: &str = "mock-embed-key";
const EMBED_DIM: usize = 32;

fn api_error(error: ApiError) -> Box<dyn std::error::Error + Send + Sync> {
    format!("{:?}: {}", error.code, error.message).into()
}

/// Scripted SSE response for one `/v1/chat/completions` round.
#[derive(Debug, Clone)]
enum ScriptedCompletion {
    /// Streams incremental text deltas followed by `finish_reason: "stop"`.
    TextChunks(Vec<String>),
    /// Streams a tool call across multiple argument fragments followed by
    /// `finish_reason: "tool_calls"`.
    ToolCall {
        id: String,
        name: String,
        arguments: Value,
    },
}

impl ScriptedCompletion {
    fn to_sse(&self) -> String {
        let mut body = String::new();
        match self {
            Self::TextChunks(chunks) => {
                for (idx, chunk) in chunks.iter().enumerate() {
                    let delta = if idx == 0 {
                        json!({"role": "assistant", "content": chunk})
                    } else {
                        json!({"content": chunk})
                    };
                    let frame = json!({
                        "id": "chatcmpl-slice-test",
                        "object": "chat.completion.chunk",
                        "model": CHAT_MODEL_ID,
                        "choices": [{
                            "index": 0,
                            "delta": delta,
                            "finish_reason": null,
                        }],
                    });
                    body.push_str(&format!("data: {frame}\n\n"));
                }
                let done_frame = json!({
                    "id": "chatcmpl-slice-test",
                    "object": "chat.completion.chunk",
                    "model": CHAT_MODEL_ID,
                    "choices": [{
                        "index": 0,
                        "delta": {},
                        "finish_reason": "stop",
                    }],
                    "usage": {
                        "prompt_tokens": 128,
                        "completion_tokens": 24,
                        "total_tokens": 152,
                    },
                });
                body.push_str(&format!("data: {done_frame}\n\n"));
                body.push_str("data: [DONE]\n\n");
            }
            Self::ToolCall {
                id,
                name,
                arguments,
            } => {
                let args_str = arguments.to_string();
                let split_at = args_str
                    .char_indices()
                    .nth(args_str.chars().count() / 2)
                    .map_or(args_str.len(), |(byte_idx, _)| byte_idx);
                let first_part = args_str.get(..split_at).unwrap_or_default();
                let second_part = args_str.get(split_at..).unwrap_or_default();

                let frames = [
                    json!({
                        "id": "chatcmpl-slice-tool",
                        "object": "chat.completion.chunk",
                        "model": CHAT_MODEL_ID,
                        "choices": [{
                            "index": 0,
                            "delta": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "index": 0,
                                    "id": id,
                                    "type": "function",
                                    "function": {
                                        "name": name,
                                        "arguments": first_part,
                                    },
                                }],
                            },
                            "finish_reason": null,
                        }],
                    }),
                    json!({
                        "id": "chatcmpl-slice-tool",
                        "object": "chat.completion.chunk",
                        "model": CHAT_MODEL_ID,
                        "choices": [{
                            "index": 0,
                            "delta": {
                                "tool_calls": [{
                                    "index": 0,
                                    "function": {
                                        "arguments": second_part,
                                    },
                                }],
                            },
                            "finish_reason": null,
                        }],
                    }),
                    json!({
                        "id": "chatcmpl-slice-tool",
                        "object": "chat.completion.chunk",
                        "model": CHAT_MODEL_ID,
                        "choices": [{
                            "index": 0,
                            "delta": {},
                            "finish_reason": "tool_calls",
                        }],
                        "usage": {
                            "prompt_tokens": 144,
                            "completion_tokens": 16,
                            "total_tokens": 160,
                        },
                    }),
                ];
                for frame in frames {
                    body.push_str(&format!("data: {frame}\n\n"));
                }
                body.push_str("data: [DONE]\n\n");
            }
        }
        body
    }
}

struct ChatServerState {
    queue: Mutex<VecDeque<ScriptedCompletion>>,
    requests: Mutex<Vec<Value>>,
}

impl ChatServerState {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(VecDeque::new()),
            requests: Mutex::new(Vec::new()),
        })
    }

    fn enqueue(&self, turn: ScriptedCompletion) {
        self.queue.lock().push_back(turn);
    }

    fn recorded_requests(&self) -> Vec<Value> {
        self.requests.lock().clone()
    }

    fn clear_requests(&self) {
        self.requests.lock().clear();
    }
}

struct ScriptedChatResponder {
    state: Arc<ChatServerState>,
}

impl Respond for ScriptedChatResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let parsed = serde_json::from_slice::<Value>(&request.body).unwrap_or(Value::Null);
        self.state.requests.lock().push(parsed);
        let scripted = self.state.queue.lock().pop_front().unwrap_or_else(|| {
            ScriptedCompletion::TextChunks(vec!["Fallback response.".to_owned()])
        });
        ResponseTemplate::new(200)
            .insert_header("content-type", "text/event-stream")
            .set_body_string(scripted.to_sse())
    }
}

/// Deterministic bag-of-tokens hashed embedding responder so hybrid vector +
/// BM25 search works end-to-end without any GGUF weights.
struct DeterministicEmbedResponder;

impl DeterministicEmbedResponder {
    fn embed_text(text: &str) -> Vec<f32> {
        let mut vec = vec![0.0_f32; EMBED_DIM];
        let mut count = 0usize;
        for token in text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
        {
            let lower = token.to_ascii_lowercase();
            let mut hash: u64 = 14_695_981_039_346_656_037;
            for byte in lower.as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(1_099_511_628_211);
            }
            let bucket = usize::try_from(hash % (EMBED_DIM as u64)).unwrap_or(0);
            if let Some(slot) = vec.get_mut(bucket) {
                *slot += 1.0;
                count += 1;
            }
        }
        if count == 0 {
            if let Some(first) = vec.first_mut() {
                *first = 1.0;
            }
        }
        let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > 0.0 {
            for value in &mut vec {
                *value /= norm;
            }
        }
        vec
    }
}

impl Respond for DeterministicEmbedResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let parsed = serde_json::from_slice::<Value>(&request.body).unwrap_or(Value::Null);
        let inputs: Vec<String> = parsed
            .get("input")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let data: Vec<Value> = inputs
            .iter()
            .enumerate()
            .map(|(index, text)| {
                json!({
                    "index": index,
                    "object": "embedding",
                    "embedding": Self::embed_text(text),
                })
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({
            "model": EMBED_MODEL_ID,
            "object": "list",
            "usage": {
                "prompt_tokens": inputs.len() * 8,
                "total_tokens": inputs.len() * 8,
            },
            "data": data,
        }))
    }
}

struct TokenizeResponder;

impl Respond for TokenizeResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let parsed = serde_json::from_slice::<Value>(&request.body).unwrap_or(Value::Null);
        let content = parsed
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let token_count = content.split_whitespace().count().saturating_add(2);
        ResponseTemplate::new(200).set_body_json(json!({
            "tokens": vec![1u32; token_count],
        }))
    }
}

struct MockEmbeddingStarter {
    endpoint: String,
}

#[async_trait::async_trait]
impl EmbeddingServerStarter for MockEmbeddingStarter {
    async fn header(&self, _gguf: &Path) -> Option<EmbeddingHeader> {
        Some(EmbeddingHeader {
            architecture: Some("qwen3".to_owned()),
            trained_tokens: Some(8_192),
            dimension: Some(EMBED_DIM as u32),
            pooling_type: Some(3),
            file_type: Some(1),
        })
    }

    async fn accelerated(&self) -> bool {
        false
    }

    async fn start(
        &self,
        _launch: &EmbeddingLaunch,
    ) -> lattice_core::shared::error::Result<Arc<RunningLlamaServer>> {
        Ok(Arc::new(RunningLlamaServer::new(
            self.endpoint.clone(),
            EMBED_API_KEY,
            None,
            Arc::new(|| true),
        )))
    }
}

struct SliceHarness {
    _workdir: tempfile::TempDir,
    root: std::path::PathBuf,
    _server: MockServer,
    chat_state: Arc<ChatServerState>,
    container: Container,
}

impl SliceHarness {
    async fn start() -> TestResult<Self> {
        let workdir = tempfile::Builder::new()
            .prefix("lattice-chat-slice-")
            .tempdir()?;
        let root = workdir.path().canonicalize()?;
        let app_data = root.join("app-data");
        std::fs::create_dir_all(&app_data)?;

        let server = MockServer::start().await;
        let chat_state = ChatServerState::new();

        Mock::given(method("GET"))
            .and(path("/health"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "ok"})))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/props"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "total_slots": 2,
                "default_generation_settings": { "n_ctx": 32_768 },
            })))
            .mount(&server)
            .await;

        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "object": "list",
                "data": [{ "id": CHAT_MODEL_ID, "object": "model" }],
            })))
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/tokenize"))
            .respond_with(TokenizeResponder)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/embeddings"))
            .respond_with(DeterministicEmbedResponder)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(ScriptedChatResponder {
                state: Arc::clone(&chat_state),
            })
            .mount(&server)
            .await;

        let mut settings = SettingsDto::default();
        settings.llm.provider = LLMProvider::Llamacpp;
        settings.llm.llama_cpp.url = server.uri();
        settings.llm.llama_cpp.model = CHAT_MODEL_ID.to_owned();
        settings.llm.model = CHAT_MODEL_ID.to_owned();
        settings.llm.verification.enabled = false;
        settings.llm.bounded_conversation_memory = false;
        settings.llm.router.enabled = false;
        settings.search.retrieval_tuning.sufficiency_retry_enabled = false;

        SettingsRepository::new(app_data.clone())
            .await?
            .save_all(&settings)
            .await?;

        let connection = setup_database(app_data.join("lattice.db")).await?;
        let container = Container::new(
            connection.database().clone(),
            None,
            &settings.llm.ollama_url,
            &settings.llm.model,
            app_data,
            Arc::default(),
        )
        .await?
        .with_embedding_starter(Arc::new(MockEmbeddingStarter {
            endpoint: server.uri(),
        }));

        // Register and activate a dummy local GGUF artifact so the real
        // indexing + vector search pipeline activates against the mock server.
        let gguf_path = root.join("mock-embed.gguf");
        std::fs::write(&gguf_path, b"GGUF-MOCK-EMBEDDING-FIXTURE-V1")?;
        let gguf_size = i64::try_from(std::fs::metadata(&gguf_path)?.len())?;
        let embed_model = DownloadedModel::new(
            uuid::Uuid::new_v4().to_string(),
            EMBED_MODEL_ID.to_owned(),
            EMBED_MODEL_ID.to_owned(),
            ModelLocation::LocalFile { path: gguf_path },
            gguf_size,
            "qwen3".to_owned(),
            None,
        )?;
        container.downloaded_models().save(&embed_model).await?;
        set_active_embedding_model_impl(&container, EMBED_MODEL_ID).await?;
        let loaded_embed = container.get_or_load_embedding().await?;
        assert_eq!(loaded_embed.dimension(), EMBED_DIM);

        Ok(Self {
            _workdir: workdir,
            root,
            _server: server,
            chat_state,
            container,
        })
    }

    async fn index_markdown(&self, filename: &str, contents: &str) -> TestResult<String> {
        let docs_dir = self.root.join("staging-docs");
        std::fs::create_dir_all(&docs_dir)?;
        let file_path = docs_dir.join(filename);
        std::fs::write(&file_path, contents)?;
        let response = self
            .container
            .index_file_use_case()
            .execute(IndexFileRequestDto {
                path: file_path.to_string_lossy().into_owned(),
                chunking_strategy: ChunkingStrategyDto::Semantic { max_tokens: 512 },
                tags: None,
                metadata: None,
                space_id: None,
            })
            .await?;
        assert!(
            response.chunks_created > 0,
            "indexed document {filename} must produce at least one chunk"
        );
        Ok(response.document_id)
    }
}

fn collect_events() -> (Arc<Mutex<Vec<ChatStreamEventDto>>>, ChatEventSink) {
    let events = Arc::new(Mutex::new(Vec::new()));
    let sink_events = Arc::clone(&events);
    let sink: ChatEventSink = Arc::new(move |event: ChatStreamEventDto| {
        sink_events.lock().push(event);
        Ok(())
    });
    (events, sink)
}

fn kb_preferences() -> ToolPreferences {
    ToolPreferences {
        knowledge_base: true,
        strict_sources: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn grounded_retrieval_streams_sse_and_persists_resolved_citations() -> TestResult {
    let harness = SliceHarness::start().await?;

    let doc_id = harness
        .index_markdown(
            "helios-reactor-spec.md",
            "# Helios-9 Thermal Reactor Specification\n\n\
             The Helios-9 thermal reactor operates at 417 megawatts continuous output. \
             Its primary coolant loop uses xenon-graphite circulation stabilized at 680 kelvin \
             under nominal load.\n",
        )
        .await?;

    let created = create_conversation_impl(
        CreateConversationRequestDto {
            title: "Helios Reactor Check".to_owned(),
            system_prompt: None,
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    let conv_id = created.conversation.id;

    harness
        .chat_state
        .enqueue(ScriptedCompletion::TextChunks(vec![
            "The Helios-9 thermal reactor operates at ".to_owned(),
            "417 megawatts continuous output with a xenon-graphite loop at 680 kelvin ".to_owned(),
            "[s1].".to_owned(),
        ]));

    let (events, sink) = collect_events();
    let response = run_headless_turn(
        &harness.container,
        Some(conv_id.clone()),
        "What is the continuous output and coolant temperature of the Helios-9 thermal reactor?"
            .to_owned(),
        kb_preferences(),
        sink,
    )
    .await?;

    assert_eq!(response.conversation_id, conv_id);
    assert!(
        response.message.contains("417 megawatts"),
        "final answer should carry streamed text: {}",
        response.message
    );
    assert!(
        response.message.contains("[s1]"),
        "final answer should keep inline source handle: {}",
        response.message
    );

    // 1. Verify the prompt sent to the mock server carried grounded evidence with [s1].
    let requests = harness.chat_state.recorded_requests();
    assert_eq!(
        requests.len(),
        1,
        "single grounded answer should issue exactly one chat completion call"
    );
    let request_blob = requests.first().map(Value::to_string).unwrap_or_default();
    assert!(
        request_blob.contains("417 megawatts"),
        "prompt sent to model must include retrieved passage from indexed document"
    );
    assert!(
        request_blob.contains("[s1]"),
        "prompt sent to model must include numbered source handle [s1]"
    );

    // 2. Verify streamed SSE events delivered text deltas, resolved reference, and terminal done.
    let streamed = events.lock().clone();
    let streamed_text: String = streamed
        .iter()
        .filter_map(|ev| ev.content.as_deref())
        .collect();
    assert!(
        streamed_text.contains("417 megawatts"),
        "SSE sink should receive streamed answer deltas, got: {streamed_text:?}"
    );
    assert!(
        streamed.iter().any(|ev| {
            ev.reference
                .as_ref()
                .is_some_and(|r| r.written == "[s1]" && r.kind == "source" && r.number == 1)
        }),
        "SSE sink should emit resolved [s1] ReplyReferenceDto event"
    );
    assert!(
        streamed.iter().any(|ev| ev.done),
        "SSE sink must emit terminal done=true event"
    );

    // 3. Verify response sources match our indexed document with citation_id 1.
    assert!(
        response
            .sources
            .iter()
            .any(|src| src.document_id == doc_id && src.citation_id == Some(1)),
        "response.sources must reference indexed document {doc_id} as citation 1: {:?}",
        response.sources
    );

    // 4. Reload the conversation cleanly from SQLite and verify persisted rows & ReplyPieceDto.
    let reloaded = get_conversation_messages_impl(
        GetConversationMessagesRequestDto {
            conversation_id: conv_id.clone(),
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(reloaded.total, 2);
    let user_msg = reloaded
        .messages
        .first()
        .ok_or("missing persisted user message")?;
    let assistant_msg = reloaded
        .messages
        .get(1)
        .ok_or("missing persisted assistant message")?;
    assert_eq!(user_msg.role, "user");
    assert_eq!(user_msg.status, "completed");
    assert_eq!(assistant_msg.role, "assistant");
    assert_eq!(assistant_msg.status, "completed");
    assert!(assistant_msg.content.contains("417 megawatts"));

    let metadata: Value = serde_json::from_str(
        assistant_msg
            .metadata
            .as_deref()
            .ok_or("assistant message must persist metadata JSON")?,
    )?;
    let persisted_refs = metadata
        .get("references")
        .and_then(Value::as_array)
        .ok_or("assistant metadata must persist resolved references array")?;
    assert!(
        persisted_refs.iter().any(|entry| {
            entry.get("prefix").and_then(Value::as_str) == Some("s")
                && entry.get("number").and_then(Value::as_u64) == Some(1)
        }),
        "metadata.references must persist [s1] entry: {metadata}"
    );
    let persisted_sources = metadata
        .get("sources")
        .and_then(Value::as_array)
        .ok_or("assistant metadata must persist sources array")?;
    assert!(
        persisted_sources
            .iter()
            .any(|src| src.get("documentId").and_then(Value::as_str) == Some(doc_id.as_str())),
        "metadata.sources must persist indexed document id: {metadata}"
    );

    let reply_pieces = assistant_msg
        .reply
        .as_ref()
        .ok_or("reloaded assistant message must include resolved reply pieces")?;
    assert!(
        reply_pieces.iter().any(|piece| matches!(
            piece,
            ReplyPieceDto::Reference { reference }
                if reference.written == "[s1]" && reference.kind == "source" && reference.number == 1
        )),
        "reloaded ReplyPieceDto must resolve [s1] source citation: {reply_pieces:?}"
    );

    Ok(())
}

#[tokio::test]
async fn tool_call_execution_and_stagnation_guard_terminate_cleanly() -> TestResult {
    let harness = SliceHarness::start().await?;

    let _doc_id = harness
        .index_markdown(
            "aurora-mission-log.md",
            "# Aurora Orbital Transfer Mission Log\n\n\
             On Mission Day 14, thruster cluster Delta-4 executed the orbital transfer burn \
             for a total delta-v of 1,842 m/s with zero propellant imbalance.\n",
        )
        .await?;

    // --- Part A: Real tool call -> real executor result -> grounded final answer ---
    harness.chat_state.enqueue(ScriptedCompletion::ToolCall {
        id: "call_search_1".to_owned(),
        name: "semantic_search".to_owned(),
        arguments: json!({
            "query": "thruster cluster Delta-4 delta-v",
            "search_mode": "keyword",
            "limit": 5,
        }),
    });
    harness
        .chat_state
        .enqueue(ScriptedCompletion::TextChunks(vec![
            "Thruster cluster Delta-4 delivered ".to_owned(),
            "1,842 m/s delta-v on Mission Day 14 [s1].".to_owned(),
        ]));

    let (_events_a, sink_a) = collect_events();
    let response_a = run_headless_turn(
        &harness.container,
        None,
        "What delta-v did thruster cluster Delta-4 produce on Mission Day 14?".to_owned(),
        kb_preferences(),
        sink_a,
    )
    .await?;

    assert!(
        response_a.message.contains("1,842 m/s"),
        "tool-assisted turn should return grounded answer: {}",
        response_a.message
    );

    let requests_a = harness.chat_state.recorded_requests();
    assert_eq!(
        requests_a.len(),
        2,
        "tool call round + final answering round must make 2 completion calls"
    );
    let second_request_messages = requests_a
        .get(1)
        .and_then(|req| req.get("messages"))
        .and_then(Value::as_array)
        .ok_or("second completion request must carry messages array")?;
    let tool_message = second_request_messages
        .iter()
        .find(|msg| {
            msg.get("role").and_then(Value::as_str) == Some("tool")
                && msg.get("tool_call_id").and_then(Value::as_str) == Some("call_search_1")
        })
        .ok_or("second completion request must carry tool result for call_search_1")?;
    let tool_content = tool_message
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        tool_content.contains("1,842 m/s") || tool_content.contains("aurora-mission-log"),
        "real FunctionExecutor tool output must contain indexed document text, got: {tool_content}"
    );

    let gen_metrics_a = response_a
        .timing_metrics
        .as_ref()
        .and_then(|m| m.generation_subtimings.as_ref())
        .ok_or("turn should report generation_subtimings")?;
    assert_eq!(gen_metrics_a.iterations, 2);
    assert_eq!(gen_metrics_a.tool_call_count, 1);
    assert_eq!(gen_metrics_a.tool_success_count, 1);
    assert_eq!(gen_metrics_a.tool_failure_count, 0);

    // --- Part B: Repeated identical tool calls trigger PR #723 StagnationGuard ---
    harness.chat_state.clear_requests();
    let repeated_args = json!({
        "query": "thruster cluster Delta-4 delta-v",
        "search_mode": "keyword",
        "limit": 5,
    });
    for round in 1..=3 {
        harness.chat_state.enqueue(ScriptedCompletion::ToolCall {
            id: format!("call_repeat_{round}"),
            name: "semantic_search".to_owned(),
            arguments: repeated_args.clone(),
        });
    }
    harness
        .chat_state
        .enqueue(ScriptedCompletion::TextChunks(vec![
            "Concluding from gathered evidence: delta-v was 1,842 m/s [s1].".to_owned(),
        ]));

    let (_events_b, sink_b) = collect_events();
    let response_b = run_headless_turn(
        &harness.container,
        None,
        "Verify the Delta-4 orbital transfer delta-v again.".to_owned(),
        kb_preferences(),
        sink_b,
    )
    .await?;

    assert!(
        response_b.message.contains("1,842 m/s"),
        "stagnation-guarded turn should still conclude cleanly with an answer: {}",
        response_b.message
    );

    let requests_b = harness.chat_state.recorded_requests();
    assert_eq!(
        requests_b.len(),
        4,
        "3 identical tool rounds hit SAME_RESULT_LIMIT=3 and force round 4 before max_tool_rounds=5"
    );
    let forced_request = requests_b
        .get(3)
        .ok_or("missing forced answering round request")?;
    assert_eq!(
        forced_request.get("tool_choice").and_then(Value::as_str),
        Some("none"),
        "stagnation guard must forbid further tool calls on the forced answering round"
    );
    let forced_text = forced_request.to_string();
    assert!(
        forced_text.contains("repeated a tool call that keeps bringing back the same result"),
        "forced answering round must include REPEATED_CALLS_INSTRUCTION: {forced_text}"
    );

    let gen_metrics_b = response_b
        .timing_metrics
        .as_ref()
        .and_then(|m| m.generation_subtimings.as_ref())
        .ok_or("stagnation turn should report generation_subtimings")?;
    assert_eq!(gen_metrics_b.iterations, 4);
    assert_eq!(gen_metrics_b.tool_call_count, 3);
    assert_eq!(gen_metrics_b.tool_success_count, 3);

    Ok(())
}

#[tokio::test]
async fn tangent_fork_isolation_and_message_deletion_consistency() -> TestResult {
    let harness = SliceHarness::start().await?;

    let _doc_id = harness
        .index_markdown(
            "meridian-protocol.md",
            "# Meridian Consensus Protocol\n\n\
             Meridian rotates block proposers every 12 epochs using verifiable delay beacons \
             and requires a two-thirds supermajority quorum for finality.\n",
        )
        .await?;

    // Turn 1 on parent conversation.
    harness
        .chat_state
        .enqueue(ScriptedCompletion::TextChunks(vec![
            "Meridian rotates proposers every 12 epochs using verifiable delay beacons [s1]."
                .to_owned(),
        ]));
    let (_ev1, sink1) = collect_events();
    let turn1 = run_headless_turn(
        &harness.container,
        None,
        "How often does Meridian rotate block proposers?".to_owned(),
        kb_preferences(),
        sink1,
    )
    .await?;
    let parent_id = turn1.conversation_id.clone();

    // Turn 2 on parent conversation -> 4 messages total.
    harness
        .chat_state
        .enqueue(ScriptedCompletion::TextChunks(vec![
            "Finality requires a two-thirds supermajority quorum [s1].".to_owned(),
        ]));
    let (_ev2, sink2) = collect_events();
    let turn2 = run_headless_turn(
        &harness.container,
        Some(parent_id.clone()),
        "What quorum threshold is required for Meridian finality?".to_owned(),
        kb_preferences(),
        sink2,
    )
    .await?;
    assert_eq!(turn2.messages.len(), 4);

    let first_user_id = turn2
        .messages
        .first()
        .ok_or("missing first user message")?
        .id
        .clone();
    let first_assistant_id = turn2
        .messages
        .get(1)
        .ok_or("missing first assistant message")?
        .id
        .clone();
    let second_assistant_id = turn2
        .messages
        .get(3)
        .ok_or("missing second assistant message")?
        .id
        .clone();

    // 1. Open a tangent anchored to parent's first assistant message.
    let tangent = create_conversation_tangent_impl(
        CreateTangentRequestDto {
            conversation_id: parent_id.clone(),
            message_id: first_assistant_id.clone(),
            selected_text: "verifiable delay beacons".to_owned(),
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(tangent.parent_conversation_id, parent_id);
    assert_eq!(
        tangent.source_message_id.as_deref(),
        Some(first_assistant_id.as_str())
    );
    assert_eq!(tangent.selected_text, "verifiable delay beacons");

    let listed_tangents = list_conversation_tangents_impl(parent_id.clone(), &harness.container)
        .await
        .map_err(api_error)?;
    assert_eq!(listed_tangents.len(), 1);
    assert_eq!(
        listed_tangents.first().map(|t| t.conversation_id.as_str()),
        Some(tangent.conversation_id.as_str())
    );

    // Run a turn inside the tangent and confirm parent message count is unchanged.
    harness
        .chat_state
        .enqueue(ScriptedCompletion::TextChunks(vec![
            "Verifiable delay beacons prevent proposer grinding across epochs [s1].".to_owned(),
        ]));
    let (_ev_t, sink_t) = collect_events();
    let tangent_turn = run_headless_turn(
        &harness.container,
        Some(tangent.conversation_id.clone()),
        "Why does Meridian use verifiable delay beacons?".to_owned(),
        kb_preferences(),
        sink_t,
    )
    .await?;
    assert!(tangent_turn.message.contains("proposer grinding"));

    let parent_after_tangent = get_conversation_messages_impl(
        GetConversationMessagesRequestDto {
            conversation_id: parent_id.clone(),
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(
        parent_after_tangent.total, 4,
        "writing to a tangent must never mutate parent messages"
    );

    // 2. Fork the parent conversation up to its first assistant message.
    let forked = fork_conversation_impl(
        ForkConversationRequestDto {
            conversation_id: parent_id.clone(),
            up_to_message_id: Some(first_assistant_id.clone()),
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(forked.copied_message_count, 2);
    assert_eq!(
        forked.conversation.forked_from_conversation_id.as_deref(),
        Some(parent_id.as_str())
    );
    assert_eq!(
        forked.conversation.forked_from_message_id.as_deref(),
        Some(first_assistant_id.as_str())
    );

    // 3. Delete one message on parent and verify DB state + reload consistency.
    delete_conversation_message_impl(
        DeleteConversationMessageRequestDto {
            conversation_id: parent_id.clone(),
            message_id: second_assistant_id.clone(),
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;

    let parent_after_delete = get_conversation_messages_impl(
        GetConversationMessagesRequestDto {
            conversation_id: parent_id.clone(),
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(parent_after_delete.total, 3);
    assert!(
        !parent_after_delete
            .messages
            .iter()
            .any(|msg| msg.id == second_assistant_id),
        "deleted message must not reappear on reload"
    );

    // 4. Truncate parent after the first user message (regenerate/rewind path).
    let truncated = truncate_conversation_after_impl(
        TruncateConversationAfterRequestDto {
            conversation_id: parent_id.clone(),
            message_id: first_user_id.clone(),
            inclusive: false,
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(truncated.deleted_count, 2);
    assert_eq!(truncated.messages.len(), 1);
    assert_eq!(
        truncated.messages.first().map(|m| m.id.as_str()),
        Some(first_user_id.as_str())
    );

    // Confirm reload matches truncate response and forked/tangent threads stayed isolated.
    let parent_reloaded = get_conversation_messages_impl(
        GetConversationMessagesRequestDto {
            conversation_id: parent_id,
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(parent_reloaded.total, 1);

    let fork_reloaded = get_conversation_messages_impl(
        GetConversationMessagesRequestDto {
            conversation_id: forked.conversation.id,
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(
        fork_reloaded.total, 2,
        "deleting/truncating parent messages must not affect forked branch"
    );

    let tangent_reloaded = get_conversation_messages_impl(
        GetConversationMessagesRequestDto {
            conversation_id: tangent.conversation_id,
        },
        &harness.container,
    )
    .await
    .map_err(api_error)?;
    assert!(
        tangent_reloaded
            .messages
            .iter()
            .any(|m| m.content.contains("proposer grinding")),
        "deleting/truncating parent messages must not affect tangent transcript"
    );

    Ok(())
}
