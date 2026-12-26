//! The adapter against a wiremock `/v1/embeddings`.

use super::*;
use crate::embedding::input_policy::RETRIEVAL_CHUNK_TARGET_TOKENS;
use crate::embedding::prefixes::{E5, NONE, QWEN3_INSTRUCT};
use lattice_core::domain::models::downloaded::StoredDownloadedModel;
use lattice_core::domain::models::metadata::ModelType;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::LazyLock;
use wiremock::matchers::{body_partial_json, header, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const DIMENSION: usize = 4;
const KEY: &str = "test-key";

fn identity() -> ArtifactIdentity {
    ArtifactIdentity::from_digest(&[7; 32])
}

fn tokenizer() -> tokenizers::Tokenizer {
    use tokenizers::models::wordlevel::WordLevel;
    use tokenizers::pre_tokenizers::whitespace::Whitespace;
    let vocab = [("[UNK]".to_owned(), 0), ("word".to_owned(), 1)]
        .into_iter()
        .collect();
    let mut tokenizer = tokenizers::Tokenizer::new(
        WordLevel::builder()
            .vocab(vocab)
            .unk_token("[UNK]".into())
            .build()
            .unwrap(),
    );
    tokenizer.with_pre_tokenizer(Whitespace);
    tokenizer
}

fn header_for(architecture: &str, pooling_type: Option<u32>) -> EmbeddingHeader {
    EmbeddingHeader {
        architecture: Some(architecture.to_owned()),
        trained_tokens: Some(32_768),
        dimension: Some(DIMENSION as u32),
        pooling_type,
        file_type: Some(1),
    }
}

fn facts() -> EmbeddingModelFacts {
    EmbeddingModelFacts::from_header(header_for("qwen3", Some(3)), identity(), "Test embedder")
        .unwrap()
}

fn running(uri: &str, alive: bool) -> Arc<RunningLlamaServer> {
    Arc::new(RunningLlamaServer::new(
        uri,
        KEY,
        Some(1),
        Arc::new(move || alive),
    ))
}

fn service(uri: &str, prefixes: &'static EmbeddingPrefixes) -> LlamaEmbeddingService {
    LlamaEmbeddingService::connect(running(uri, true), facts(), prefixes).expect("loopback client")
}

/// Answers every input with a vector whose first element is the input's
/// position, `width` wide; `shuffled` lists them in reverse, as the server is
/// free to.
struct Echo {
    width: usize,
    shuffled: bool,
}

impl Respond for Echo {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let inputs = body["input"].as_array().unwrap();
        let mut data: Vec<serde_json::Value> = (0..inputs.len())
            .map(|index| {
                let mut embedding = vec![0.0_f32; self.width];
                embedding[0] = index as f32;
                serde_json::json!({ "index": index, "object": "embedding", "embedding": embedding })
            })
            .collect();
        if self.shuffled {
            data.reverse();
        }
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "model": "test",
            "object": "list",
            "usage": { "prompt_tokens": inputs.len(), "total_tokens": inputs.len() },
            "data": data,
        }))
    }
}

async fn echo_server(width: usize, shuffled: bool) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(Echo { width, shuffled })
        .mount(&server)
        .await;
    server
}

/// The `input` arrays the server received, request by request.
async fn sent(server: &MockServer) -> Vec<Vec<String>> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path() == "/v1/embeddings")
        .map(|request| {
            let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
            serde_json::from_value(body["input"].clone()).unwrap()
        })
        .collect()
}

static WORDS: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\w+|[^\w\s]+").unwrap());

/// What the mock server counts `text` as: three tokens a word or run of
/// punctuation, which a WordLevel `tokenizer()` counts as one, and two for
/// the BOS and EOS that a whole embedding input carries.
fn server_count(text: &str) -> usize {
    3 * WORDS.find_iter(text).count() + 2
}

/// Answers `/tokenize` with `server_count` tokens for the request's content.
struct Tokenize;

impl Respond for Tokenize {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let content = body["content"].as_str().unwrap_or_default();
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "tokens": vec![0; server_count(content)]
        }))
    }
}

/// Mounts `Tokenize` for a count that sends the server's key and asks for the
/// whole input's special tokens, as `/v1/embeddings` tokenizes it.
async fn mount_tokenize(server: &MockServer) {
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .and(body_partial_json(
            serde_json::json!({"add_special": true, "parse_special": true}),
        ))
        .respond_with(Tokenize)
        .mount(server)
        .await;
}

async fn counting_server() -> MockServer {
    let server = echo_server(DIMENSION, false).await;
    mount_tokenize(&server).await;
    server
}

fn texts(items: &[&str]) -> Vec<String> {
    items.iter().map(|text| (*text).to_owned()).collect()
}

#[tokio::test]
async fn a_batch_comes_back_in_input_order_whatever_order_the_server_lists() {
    let server = echo_server(DIMENSION, true).await;
    let service = service(&server.uri(), &NONE);

    let vectors = service
        .embed_batch(&texts(&["one", "two", "three"]))
        .await
        .unwrap();

    let firsts: Vec<f32> = vectors.iter().map(|v| v[0]).collect();
    assert_eq!(firsts, vec![0.0, 1.0, 2.0]);
    assert_eq!(sent(&server).await.len(), 1, "one request for the batch");
}

#[tokio::test]
async fn queries_carry_the_instruction_and_are_cached_while_documents_go_bare() {
    let server = echo_server(DIMENSION, false).await;
    let service = service(&server.uri(), &QWEN3_INSTRUCT);

    service.embed_query("capital of france").await.unwrap();
    service.embed_query("capital of france").await.unwrap();
    service
        .embed_batch(&texts(&["Paris is the capital."]))
        .await
        .unwrap();

    let sent = sent(&server).await;
    assert_eq!(sent.len(), 2, "the repeated query comes from the cache");
    assert_eq!(
        sent[0],
        vec![QWEN3_INSTRUCT.query_input("capital of france").into_owned()]
    );
    assert!(sent[0][0].starts_with("Instruct: "));
    assert_eq!(sent[1], vec!["Paris is the capital.".to_owned()]);
    assert_eq!(service.model_identity(), identity().as_str());
}

#[tokio::test]
async fn a_family_that_prefixes_both_sides_sends_both_and_names_its_space() {
    let server = echo_server(DIMENSION, false).await;
    let service = service(&server.uri(), &E5);

    service.embed_query("capital of france").await.unwrap();
    service.embed_batch(&texts(&["Paris is"])).await.unwrap();

    let sent = sent(&server).await;
    assert_eq!(sent[0], vec!["query: capital of france".to_owned()]);
    assert_eq!(sent[1], vec!["passage: Paris is".to_owned()]);
    assert_eq!(
        service.model_identity(),
        format!("{}+prefix-e5", identity().as_str())
    );
}

#[tokio::test]
async fn an_over_long_input_is_a_bug_reported_with_both_numbers() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": {
                "code": 400,
                "message": "input is too large",
                "type": "exceed_context_size_error",
                "n_prompt_tokens": 3002,
                "n_ctx": 2048
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let service = service(&server.uri(), &NONE);

    let error = service.embed_batch(&texts(&["long"])).await.unwrap_err();

    let AppError::InvalidInput(message) = error else {
        panic!("expected InvalidInput, got {error:?}");
    };
    assert!(
        message.contains("3002") && message.contains("2048"),
        "{message}"
    );
}

#[tokio::test]
async fn a_server_error_is_returned_with_its_text_and_never_retried() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(ResponseTemplate::new(500).set_body_json(serde_json::json!({
            "error": { "code": 500, "message": "slot crashed", "type": "server_error" }
        })))
        .expect(1)
        .mount(&server)
        .await;
    let service = service(&server.uri(), &NONE);

    let error = service.embed_batch(&texts(&["text"])).await.unwrap_err();

    let AppError::EmbeddingFailed { reason } = error else {
        panic!("expected EmbeddingFailed, got {error:?}");
    };
    assert!(reason.contains("slot crashed"), "{reason}");
}

#[tokio::test]
async fn vectors_narrower_than_the_header_says_are_a_hard_error() {
    let server = echo_server(DIMENSION - 1, false).await;
    let service = service(&server.uri(), &NONE);

    let error = service.embed_batch(&texts(&["text"])).await.unwrap_err();

    let AppError::EmbeddingFailed { reason } = error else {
        panic!("expected EmbeddingFailed, got {error:?}");
    };
    assert!(
        reason.contains(&DIMENSION.to_string()) && reason.contains(&(DIMENSION - 1).to_string()),
        "{reason}"
    );
}

#[tokio::test]
async fn empty_text_is_refused_before_any_request() {
    let server = echo_server(DIMENSION, false).await;
    let service = service(&server.uri(), &NONE);

    assert!(matches!(
        service.embed_batch(&texts(&["text", ""])).await,
        Err(AppError::InvalidInput(_))
    ));
    assert!(matches!(
        service.embed_query("").await,
        Err(AppError::InvalidInput(_))
    ));
    assert!(sent(&server).await.is_empty());
}

/// A loopback URL nothing listens on: connecting is refused.
fn refusing_uri() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    format!("http://127.0.0.1:{port}")
}

/// Hands out `servers` in order, one a start, and fails once they run out when
/// `refuses` says to.
struct FakeStarter {
    servers: parking_lot::Mutex<Vec<Arc<RunningLlamaServer>>>,
    starts: AtomicUsize,
    /// What each start was wanted for.
    works: parking_lot::Mutex<Vec<EmbeddingWork>>,
    accelerated: bool,
    refuses: bool,
}

impl FakeStarter {
    fn new(servers: Vec<Arc<RunningLlamaServer>>) -> Arc<Self> {
        Arc::new(Self::with(servers, false, false))
    }

    /// The same on a machine with a GPU.
    fn with_gpu(servers: Vec<Arc<RunningLlamaServer>>) -> Arc<Self> {
        Arc::new(Self::with(servers, true, false))
    }

    fn with(servers: Vec<Arc<RunningLlamaServer>>, accelerated: bool, refuses: bool) -> Self {
        Self {
            servers: parking_lot::Mutex::new(servers),
            starts: AtomicUsize::new(0),
            works: parking_lot::Mutex::default(),
            accelerated,
            refuses,
        }
    }
}

#[async_trait]
impl EmbeddingServerStarter for FakeStarter {
    async fn header(&self, _: &Path) -> Option<EmbeddingHeader> {
        Some(header_for("qwen3", Some(3)))
    }
    async fn accelerated(&self) -> bool {
        self.accelerated
    }
    async fn start(&self, launch: &EmbeddingLaunch) -> Result<Arc<RunningLlamaServer>> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.works.lock().push(launch.work);
        let mut servers = self.servers.lock();
        if servers.is_empty() && self.refuses {
            return Err(AppError::ModelLoadFailed("refused".into()));
        }
        assert!(!servers.is_empty(), "more starts than servers");
        Ok(servers.remove(0))
    }
}

/// A live server holding nothing of the GPU: on the integrated one or the CPU.
fn off_the_gpu(uri: &str) -> Arc<RunningLlamaServer> {
    Arc::new(RunningLlamaServer::new(uri, KEY, None, Arc::new(|| true)))
}

#[test]
fn indexing_threshold_stays_equal_to_the_passage_index_batch_size() {
    assert_eq!(
        INDEXING_PASSAGES,
        lattice_index::passage_index::build::BATCH_SIZE
    );
}

/// A batch big enough to count as indexing.
fn full_batch() -> Vec<String> {
    (0..INDEXING_PASSAGES)
        .map(|passage| format!("passage {passage}"))
        .collect()
}

/// A local GGUF row, as a download leaves it.
fn local_model(dir: &Path) -> DownloadedModel {
    let gguf = dir.join("Qwen3-Embedding-0.6B-f16.gguf");
    std::fs::write(&gguf, b"GGUF").unwrap();
    DownloadedModel::from_db(StoredDownloadedModel {
        id: "row-1".into(),
        model_name: "Qwen3 Embedding 0.6B".into(),
        model_id: "qwen3-embedding-0.6b".into(),
        location: ModelLocation::LocalFile { path: gguf },
        file_size_bytes: 4,
        model_type: ModelType::TextEmbeddings,
        architecture: "qwen3".into(),
        downloaded_at: chrono::Utc::now(),
        last_used_at: None,
        use_count: 0,
        is_active_for_chat: false,
        is_active_for_embedding: true,
        metadata: None,
        is_active_for_utility: false,
        embedding_artifact_identity: Some(identity()),
    })
}

#[tokio::test]
async fn a_dead_server_is_started_again_once_and_the_batch_sent_again() {
    let dir = tempfile::tempdir().unwrap();
    let live = echo_server(DIMENSION, false).await;
    let starter = FakeStarter::new(vec![
        running(&refusing_uri(), false),
        running(&live.uri(), true),
    ]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    let vectors = service.embed_batch(&texts(&["one", "two"])).await.unwrap();

    assert_eq!(vectors.len(), 2);
    assert_eq!(
        starter.starts.load(Ordering::SeqCst),
        2,
        "one start, one restart"
    );
    assert_eq!(sent(&live).await.len(), 1);
    assert_eq!(service.model_identity(), identity().as_str());
}

#[tokio::test]
async fn a_server_that_dies_again_after_its_restart_is_reported_not_retried() {
    let dir = tempfile::tempdir().unwrap();
    let starter = FakeStarter::new(vec![
        running(&refusing_uri(), false),
        running(&refusing_uri(), false),
    ]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    let error = service.embed_batch(&texts(&["one"])).await.unwrap_err();

    let AppError::EmbeddingFailed { reason } = error else {
        panic!("expected EmbeddingFailed, got {error:?}");
    };
    assert!(reason.contains("started again"), "{reason}");
    assert_eq!(starter.starts.load(Ordering::SeqCst), 2, "no loop");
}

#[tokio::test]
async fn a_refused_connection_to_a_live_process_is_returned_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let starter = FakeStarter::new(vec![running(&refusing_uri(), true)]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    assert!(matches!(
        service.embed_batch(&texts(&["one"])).await,
        Err(AppError::EmbeddingFailed { .. })
    ));
    assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_full_batch_brings_a_server_kept_off_the_gpu_onto_it() {
    let dir = tempfile::tempdir().unwrap();
    let (off, on) = (
        echo_server(DIMENSION, false).await,
        echo_server(DIMENSION, false).await,
    );
    let starter = FakeStarter::with_gpu(vec![off_the_gpu(&off.uri()), running(&on.uri(), true)]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    service.embed_batch(&full_batch()).await.unwrap();
    service.embed_batch(&full_batch()).await.unwrap();

    assert_eq!(
        *starter.works.lock(),
        [EmbeddingWork::Light, EmbeddingWork::Indexing],
        "moved once, by the first batch"
    );
    assert!(sent(&off).await.is_empty());
    assert_eq!(sent(&on).await.len(), 2);
}

/// A search or a few passages are not worth a chat model's reload.
#[tokio::test]
async fn a_query_and_a_small_batch_stay_where_the_server_is() {
    let dir = tempfile::tempdir().unwrap();
    let server = echo_server(DIMENSION, false).await;
    let starter = FakeStarter::with_gpu(vec![off_the_gpu(&server.uri())]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    service.embed_query("query").await.unwrap();
    service.embed_single("passage").await.unwrap();
    let mut small = full_batch();
    small.pop();
    service.embed_batch(&small).await.unwrap();

    assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
    assert_eq!(sent(&server).await.len(), 3);
}

/// Off the GPU is where a machine with none runs by design.
#[tokio::test]
async fn a_machine_without_a_gpu_indexes_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let server = echo_server(DIMENSION, false).await;
    let starter = FakeStarter::new(vec![off_the_gpu(&server.uri())]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    service.embed_batch(&full_batch()).await.unwrap();

    assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_server_that_cannot_move_keeps_indexing_where_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let server = echo_server(DIMENSION, false).await;
    let starter = Arc::new(FakeStarter::with(
        vec![off_the_gpu(&server.uri())],
        true,
        true,
    ));
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    let vectors = service.embed_batch(&full_batch()).await.unwrap();

    assert_eq!(vectors.len(), INDEXING_PASSAGES);
    assert_eq!(starter.starts.load(Ordering::SeqCst), 2);
    assert_eq!(sent(&server).await.len(), 1);
}

#[tokio::test]
async fn move_to_gpu_backs_off_and_preserves_live_when_server_stays_off_gpu() {
    let dir = tempfile::tempdir().unwrap();
    let server = echo_server(DIMENSION, false).await;
    let shared_cpu = off_the_gpu(&server.uri());
    let starter = FakeStarter::with_gpu(vec![
        Arc::clone(&shared_cpu),
        Arc::clone(&shared_cpu),
        Arc::clone(&shared_cpu),
    ]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();
    let initial_live = service.current();

    service.embed_batch(&full_batch()).await.unwrap();
    service.embed_batch(&full_batch()).await.unwrap();
    service.embed_batch(&full_batch()).await.unwrap();

    assert_eq!(
        starter.starts.load(Ordering::SeqCst),
        2,
        "initial start + one throttled move_to_gpu probe; subsequent batches respect backoff"
    );
    assert!(
        Arc::ptr_eq(&initial_live, &service.current()),
        "Live (and its tokenizer cache) must not be replaced when the same server handle is returned"
    );
}

/// What brings a dead server back decides what it may take for the GPU: a chat
/// model unloaded for one query would reload for the next message.
#[tokio::test]
async fn a_dead_server_comes_back_for_the_work_that_found_it() {
    let dir = tempfile::tempdir().unwrap();
    let live = echo_server(DIMENSION, false).await;
    let starter = FakeStarter::with_gpu(vec![
        running(&refusing_uri(), false),
        running(&refusing_uri(), false),
        running(&live.uri(), true),
    ]);
    let service =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity())
            .await
            .unwrap();

    assert!(service.embed_query("query").await.is_err());
    service.embed_batch(&full_batch()).await.unwrap();

    assert_eq!(
        *starter.works.lock(),
        [
            EmbeddingWork::Light,
            EmbeddingWork::Light,
            EmbeddingWork::Indexing
        ]
    );
}

#[test]
fn a_header_without_pooled_output_is_refused_with_the_reason() {
    for pooling_type in [None, Some(0), Some(4)] {
        let error = EmbeddingModelFacts::from_header(
            header_for("qwen3", pooling_type),
            identity(),
            "Test embedder",
        )
        .unwrap_err();
        let AppError::ModelLoadFailed(message) = error else {
            panic!("expected ModelLoadFailed, got {error:?}");
        };
        assert!(message.contains("pool"), "{message}");
    }
    assert_eq!(facts().pooling, Pooling::Last);
}

#[test]
fn the_window_is_the_trained_one_up_to_the_longest_passage() {
    assert_eq!(facts().window_tokens(), 2048);
    let small = EmbeddingModelFacts::from_header(
        EmbeddingHeader {
            trained_tokens: Some(512),
            ..header_for("bert", Some(2))
        },
        identity(),
        "MiniLM",
    )
    .unwrap();
    assert_eq!(small.window_tokens(), 512);
    let launch = EmbeddingLaunch::new("/m.gguf".into(), &facts(), true);
    assert_eq!(launch.context_tokens(), SERVER_SLOTS * 2048);
}

/// The one function search keys its index with before the model loads, and
/// the loaded model reports: the file hash, plus the document prefix when
/// the family has one.
#[test]
fn the_space_identity_is_the_file_hash_plus_any_document_prefix() {
    let qwen = resolve_prefixes("qwen3-embedding-0.6b", "qwen3");
    assert_eq!(qwen, &QWEN3_INSTRUCT);
    assert_eq!(space_identity(&identity(), qwen), identity().as_str());
    assert_eq!(
        resolve_prefixes("Qwen3-Embedding-0.6B-f16.gguf", "qwen3"),
        &QWEN3_INSTRUCT
    );
    assert_eq!(
        resolve_prefixes("my-own-embedder", "qwen3"),
        &QWEN3_INSTRUCT
    );
    assert_eq!(resolve_prefixes("my-own-embedder", "bert"), &NONE);
    let e5 = resolve_prefixes("intfloat/e5-base-v2", "bert");
    assert_eq!(
        space_identity(&identity(), e5),
        format!("{}+prefix-e5", identity().as_str())
    );
}

/// A started service over `servers`, with a WordLevel `tokenizer.json` beside
/// its GGUF, which counts nothing like the mock server does.
async fn started_beside_a_tokenizer(
    dir: &Path,
    starter: &Arc<FakeStarter>,
) -> LlamaEmbeddingService {
    tokenizer().save(dir.join("tokenizer.json"), false).unwrap();
    let started =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir), identity()).await;
    assert!(started.is_ok(), "{:?}", started.as_ref().err());
    started.unwrap()
}

#[tokio::test]
async fn passages_are_split_by_the_servers_counts_not_a_tokenizer_jsons() {
    let dir = tempfile::tempdir().unwrap();
    let server = counting_server().await;
    let starter = FakeStarter::new(vec![running(&server.uri(), true)]);
    let service = started_beside_a_tokenizer(dir.path(), &starter).await;
    let context = "Title\n\n";
    // 200 words are 200 tokens to the tokenizer.json and 602 to the server,
    // which is over the chunk target either way it is spent.
    let text = "word ".repeat(200);
    assert!(
        200 < RETRIEVAL_CHUNK_TARGET_TOKENS && server_count(&text) > RETRIEVAL_CHUNK_TARGET_TOKENS
    );

    let result = service.split_text(&text, context).await;

    assert!(result.is_ok(), "{result:?}");
    let chunks = result.unwrap_or_default();
    assert!(
        chunks.len() >= 2,
        "the server's count is over the target: {} chunks",
        chunks.len()
    );
    for chunk in &chunks {
        let counted = format!("{}{context}{}", service.prefixes.document, chunk.text);
        assert_eq!(chunk.token_count, server_count(&counted), "{counted:?}");
    }
}

#[tokio::test]
async fn a_stored_chunk_is_measured_by_the_servers_count_of_it() {
    let server = counting_server().await;
    let service = service(&server.uri(), &NONE);
    let text = "a short stored chunk of eight words here";

    let result = service.window_parts(text).await;

    assert!(result.is_ok(), "{result:?}");
    let parts = result.unwrap_or_default();
    assert_eq!(parts.len(), 1);
    assert_eq!(
        parts.first().map(|part| part.token_count),
        Some(server_count(&service.prefixes.document_input(text)))
    );
}

#[tokio::test]
async fn a_count_on_a_dead_server_starts_it_once_for_light_work_and_the_new_server_answers() {
    let dir = tempfile::tempdir().unwrap();
    let live = counting_server().await;
    let starter = FakeStarter::new(vec![
        running(&refusing_uri(), false),
        running(&live.uri(), true),
    ]);
    let service = started_beside_a_tokenizer(dir.path(), &starter).await;
    let text = "count these words";

    let counted = TokenCounter::count(&service, text).await;

    assert_eq!(counted.ok(), Some(server_count(text)));
    assert_eq!(
        starter.starts.load(Ordering::SeqCst),
        2,
        "one start, one restart"
    );
    assert_eq!(
        *starter.works.lock(),
        [EmbeddingWork::Light, EmbeddingWork::Light]
    );
}

#[tokio::test]
async fn a_gguf_with_no_tokenizer_json_beside_it_starts() {
    let dir = tempfile::tempdir().unwrap();
    let starter = FakeStarter::new(vec![running(&refusing_uri(), true)]);

    let started =
        LlamaEmbeddingService::start(starter.clone(), &local_model(dir.path()), identity()).await;

    assert!(started.is_ok(), "{:?}", started.as_ref().err());
    assert_eq!(starter.starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_count_from_a_dead_server_that_cannot_be_restarted_is_a_network_error() {
    let service = LlamaEmbeddingService::connect(running(&refusing_uri(), false), facts(), &NONE)
        .expect("loopback client");

    let counted = TokenCounter::count(&service, "some words").await;

    assert!(matches!(&counted, Err(AppError::Network(_))), "{counted:?}");
}

#[tokio::test]
async fn embedding_request_has_generous_bounded_timeout_and_aborts_wedged_server() {
    use std::time::Duration;

    assert!(
        client::EMBED_REQUEST_TIMEOUT >= Duration::from_secs(180)
            && client::EMBED_REQUEST_TIMEOUT <= Duration::from_secs(300),
        "EMBED_REQUEST_TIMEOUT={:?} should stay generous for CPU-only batches while still bounded",
        client::EMBED_REQUEST_TIMEOUT
    );

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_secs(5))
                .set_body_json(serde_json::json!({"data": []})),
        )
        .mount(&server)
        .await;

    let http = lattice_core::shared::http::loopback_client_builder()
        .build()
        .unwrap();
    let running_server = running(&server.uri(), true);
    let err = client::embed_with_timeout(
        &http,
        &running_server,
        &["hello".to_string()],
        Duration::from_millis(50),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, AppError::EmbeddingFailed { .. }), "{err:?}");
}
