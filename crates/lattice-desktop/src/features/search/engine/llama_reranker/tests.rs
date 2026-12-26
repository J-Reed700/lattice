//! The adapter against a wiremock `/v1/rerank`.

use super::*;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

const KEY: &str = "test-key";

/// An address nothing listens on.
const NOWHERE: &str = "http://127.0.0.1:9";

/// Starts "servers" at `uri`: the first `dead` of them already gone and
/// listening nowhere, none at all when it `fails`. Remembers every launch.
struct FakeStarter {
    uri: String,
    fails: bool,
    dead: usize,
    launches: parking_lot::Mutex<Vec<RerankLaunch>>,
    /// One token per server, held by the server's liveness check, so a dead
    /// token means that server was dropped.
    held: parking_lot::Mutex<Vec<std::sync::Weak<()>>>,
}

impl FakeStarter {
    fn new(uri: &str, fails: bool, dead: usize) -> Arc<Self> {
        Arc::new(Self {
            uri: uri.to_owned(),
            fails,
            dead,
            launches: parking_lot::Mutex::default(),
            held: parking_lot::Mutex::default(),
        })
    }

    fn at(uri: &str) -> Arc<Self> {
        Self::new(uri, false, 0)
    }

    fn starts(&self) -> usize {
        self.launches.lock().len()
    }

    /// How many servers it started are still held by someone.
    fn servers_held(&self) -> usize {
        self.held
            .lock()
            .iter()
            .filter(|token| token.strong_count() > 0)
            .count()
    }
}

#[async_trait]
impl RerankServerStarter for FakeStarter {
    async fn accelerated(&self) -> bool {
        true
    }

    async fn start(&self, launch: &RerankLaunch) -> Result<Arc<RunningLlamaServer>> {
        let started = {
            let mut launches = self.launches.lock();
            launches.push(launch.clone());
            launches.len()
        };
        if self.fails {
            return Err(AppError::ModelLoadFailed("no server today".into()));
        }
        let alive = started > self.dead;
        let uri = if alive { self.uri.as_str() } else { NOWHERE };
        let token = Arc::new(());
        self.held.lock().push(Arc::downgrade(&token));
        Ok(Arc::new(RunningLlamaServer::new(
            uri,
            KEY,
            None,
            Arc::new(move || {
                let _held = &token;
                alive
            }),
        )))
    }
}

/// Scores each document by its position, highest last, listing the results
/// best first as llama-server does.
struct ByPosition;

/// [`ByPosition`], answering long after any test's request bound.
struct Delayed;

impl Respond for Delayed {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        ByPosition
            .respond(request)
            .set_delay(Duration::from_secs(5))
    }
}

impl Respond for ByPosition {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
        let count = body["documents"].as_array().unwrap().len();
        let results: Vec<serde_json::Value> = (0..count)
            .rev()
            .map(|index| {
                serde_json::json!({ "index": index, "relevance_score": index as f32 / count as f32 })
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "model": "test",
            "object": "list",
            "usage": { "prompt_tokens": 10, "total_tokens": 10 },
            "results": results,
        }))
    }
}

async fn rerank_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/rerank"))
        .and(header("authorization", format!("Bearer {KEY}").as_str()))
        .respond_with(ByPosition)
        .mount(&server)
        .await;
    server
}

fn gguf() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let gguf = dir.path().join("qwen3-reranker-0.6b-q8_0.gguf");
    std::fs::write(&gguf, b"GGUF").unwrap();
    (dir, gguf)
}

fn documents() -> Vec<String> {
    ["first", "second", "third"]
        .iter()
        .map(|text| text.to_string())
        .collect()
}

#[tokio::test]
async fn scores_come_back_by_document_index() {
    let server = rerank_server().await;
    let (_dir, gguf) = gguf();
    let starter = FakeStarter::at(&server.uri());
    let reranker = LlamaReranker::new(&gguf, starter.clone()).expect("loopback client");

    assert!(reranker.is_available());
    let mut results = reranker.rerank("which", documents(), 3).await.unwrap();
    results.sort_by_key(|result| result.index);

    let scores: Vec<f32> = results.iter().map(|result| result.score).collect();
    assert_eq!(scores, [0.0, 1.0 / 3.0, 2.0 / 3.0]);
    let sent: serde_json::Value =
        serde_json::from_slice(&server.received_requests().await.unwrap()[0].body).unwrap();
    assert_eq!(sent["query"], "which");
    assert_eq!(sent["documents"][2], "third");
    let launches = starter.launches.lock();
    assert_eq!(launches.len(), 1);
    assert!(launches[0].gpu, "a machine with an accelerator asks for it");
    assert_eq!(launches[0].gguf, gguf);
}

#[tokio::test]
async fn one_server_answers_every_query_while_it_runs() {
    let server = rerank_server().await;
    let (_dir, gguf) = gguf();
    let starter = FakeStarter::at(&server.uri());
    let reranker = LlamaReranker::new(&gguf, starter.clone()).expect("loopback client");

    reranker.rerank("one", documents(), 3).await.unwrap();
    reranker.rerank("two", documents(), 3).await.unwrap();

    assert_eq!(starter.starts(), 1);
}

#[tokio::test]
async fn releasing_drops_the_server_and_the_next_query_starts_another() {
    let server = rerank_server().await;
    let (_dir, gguf) = gguf();
    let starter = FakeStarter::at(&server.uri());
    let reranker = LlamaReranker::new(&gguf, starter.clone()).expect("loopback client");

    reranker.rerank("which", documents(), 3).await.unwrap();
    assert_eq!((starter.starts(), starter.servers_held()), (1, 1));

    reranker.release().await;
    assert_eq!(
        starter.servers_held(),
        0,
        "nothing holds the server after release"
    );

    reranker.rerank("which", documents(), 3).await.unwrap();
    assert_eq!(starter.starts(), 2);
}

#[tokio::test]
async fn a_reranker_that_is_not_downloaded_is_unavailable_and_starts_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let starter = FakeStarter::at(NOWHERE);
    let reranker = LlamaReranker::new(dir.path().join("missing.gguf"), starter.clone())
        .expect("loopback client");

    assert!(!reranker.is_available());
    assert!(!reranker.is_available());
    assert_eq!(starter.starts(), 0);
}

#[tokio::test]
async fn a_server_that_will_not_start_leaves_the_reranker_unavailable_for_a_while() {
    let (_dir, gguf) = gguf();
    let starter = FakeStarter::new(NOWHERE, true, 0);
    let reranker = LlamaReranker::new(&gguf, starter.clone()).expect("loopback client");

    assert!(reranker.is_available());
    assert!(reranker.rerank("which", documents(), 3).await.is_err());

    assert!(!reranker.is_available(), "no start is tried per query");
    assert_eq!(starter.starts(), 1);
}

#[tokio::test]
async fn a_server_whose_process_is_gone_is_started_again() {
    let server = rerank_server().await;
    let (_dir, gguf) = gguf();
    let starter = FakeStarter::new(&server.uri(), false, 1);
    let reranker = LlamaReranker::new(&gguf, starter.clone()).expect("loopback client");

    reranker.rerank("which", documents(), 3).await.unwrap();

    assert_eq!(starter.starts(), 2);
}

/// A server too slow for the bound costs one turn its wait, not every turn.
#[tokio::test]
async fn a_server_too_slow_to_answer_rests_the_reranker() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/rerank"))
        .respond_with(Delayed)
        .mount(&server)
        .await;
    let (_dir, gguf) = gguf();
    let starter = FakeStarter::at(&server.uri());
    let mut reranker = LlamaReranker::new(&gguf, starter.clone()).expect("loopback client");
    reranker.request_timeout = Duration::from_millis(50);

    assert!(reranker.is_available());
    assert!(reranker.rerank("which", documents(), 3).await.is_err());

    assert!(!reranker.is_available());
    assert_eq!(starter.starts(), 1, "a slow server is not a dead one");
    assert!(
        reranker.server.lock().await.is_none(),
        "it is let go, so the next try places it afresh"
    );
}

#[tokio::test]
async fn a_server_error_is_reported_in_its_own_words() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/rerank"))
        .respond_with(ResponseTemplate::new(500).set_body_json(serde_json::json!({
            "error": { "code": 500, "message": "input is too large to process", "type": "server_error" }
        })))
        .mount(&server)
        .await;
    let (_dir, gguf) = gguf();
    let reranker =
        LlamaReranker::new(&gguf, FakeStarter::at(&server.uri())).expect("loopback client");

    let error = reranker
        .rerank("which", documents(), 3)
        .await
        .unwrap_err()
        .to_string();

    assert!(error.contains("input is too large to process"), "{error}");
}

#[tokio::test]
async fn serving_from_another_gguf_starts_the_next_server_from_it() {
    let server = rerank_server().await;
    let (_dir, gguf) = gguf();
    let (_other_dir, other) = self::gguf();
    let first = FakeStarter::at(&server.uri());
    let second = FakeStarter::at(&server.uri());
    let reranker = LlamaReranker::new(&gguf, first.clone()).expect("loopback client");

    reranker.rerank("which", documents(), 3).await.unwrap();
    reranker.serve_from(&other, second.clone()).await;
    reranker.rerank("which", documents(), 3).await.unwrap();

    assert_eq!(first.starts(), 1);
    assert_eq!(second.launches.lock()[0].gguf, other);
}

/// The query takes at most a quarter of the window and each passage what
/// the query and the prompt leave, at a token a character.
#[test]
fn inputs_are_cut_to_one_slot_window() {
    let query = "q".repeat(5_000);
    let long = "é".repeat(10_000);
    let (query, documents) = client::fitted(&query, vec![long, "short".into()], 4096);

    assert_eq!(query.chars().count(), 1024);
    assert_eq!(documents[0].chars().count(), 4096 - 128 - 1024);
    assert_eq!(documents[1], "short");
}

#[test]
fn a_launch_sizes_its_window_from_its_slots() {
    let launch = RerankLaunch::new(
        PathBuf::from("/models/qwen3-reranker-0.6b-q8_0.gguf"),
        false,
    );

    assert_eq!(launch.name, "qwen3-reranker-0.6b-q8_0.gguf");
    assert_eq!(launch.context_tokens(), RERANK_SLOTS * RERANK_WINDOW_TOKENS);
}

/// The bundled build's CPU path, with the flags the app launches it with.
struct OnCpu(crate::interfaces::di::modules::standalone::StandaloneServers);

#[async_trait]
impl RerankServerStarter for OnCpu {
    async fn accelerated(&self) -> bool {
        false
    }

    async fn start(&self, launch: &RerankLaunch) -> Result<Arc<RunningLlamaServer>> {
        RerankServerStarter::start(&self.0, launch).await
    }
}

/// `LATTICE_RERANKER_GGUF` names the model; run with `--ignored`.
#[tokio::test]
#[ignore = "needs the reranker GGUF and a bundled llama-server"]
async fn the_real_server_scores_the_answering_passage_highest() {
    let gguf = std::env::var("LATTICE_RERANKER_GGUF").unwrap();
    let starter = Arc::new(OnCpu(
        crate::interfaces::di::modules::standalone::StandaloneServers::from_env(),
    ));
    let reranker = LlamaReranker::new(gguf, starter).expect("loopback client");
    let passages = vec![
        "The wool market in Ghent reopened after the spring floods.".to_string(),
        "Either party may prevent renewal by giving 12 working days of written notice.".to_string(),
    ];

    assert!(reranker.is_available());
    let mut results = reranker
        .rerank("How much notice prevents renewal?", passages, 2)
        .await
        .unwrap();
    results.sort_by_key(|result| result.index);

    assert!(results[1].score > 0.5, "{results:?}");
    assert!(results[0].score < 0.5, "{results:?}");
}

#[tokio::test]
async fn timeout_on_dead_server_respects_too_slow_rest_and_does_not_restart() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/rerank"))
        .respond_with(Delayed)
        .mount(&server)
        .await;
    let (_dir, gguf) = gguf();
    let alive = Arc::new(AtomicBool::new(true));
    let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    struct SlowThenDeadStarter {
        uri: String,
        alive: Arc<AtomicBool>,
        starts: Arc<std::sync::atomic::AtomicUsize>,
    }

    #[async_trait]
    impl RerankServerStarter for SlowThenDeadStarter {
        async fn accelerated(&self) -> bool {
            true
        }
        async fn start(&self, _launch: &RerankLaunch) -> Result<Arc<RunningLlamaServer>> {
            self.starts.fetch_add(1, Ordering::SeqCst);
            let alive = Arc::clone(&self.alive);
            Ok(Arc::new(RunningLlamaServer::new(
                &self.uri,
                KEY,
                None,
                Arc::new(move || alive.load(Ordering::SeqCst)),
            )))
        }
    }

    let starter = Arc::new(SlowThenDeadStarter {
        uri: server.uri(),
        alive: Arc::clone(&alive),
        starts: Arc::clone(&starts),
    });
    let mut reranker = LlamaReranker::new(&gguf, starter).expect("loopback client");
    reranker.request_timeout = Duration::from_millis(40);
    // Flip alive=false before timeout triggers so `!server.alive()` is true when timeout lands.
    alive.store(false, Ordering::SeqCst);

    assert!(reranker.rerank("which", documents(), 3).await.is_err());
    assert_eq!(
        starts.load(Ordering::SeqCst),
        1,
        "timeout must return Err immediately without restarting despite !server.alive()"
    );
    assert!(!reranker.is_available());
    // Subsequent call while resting must not start a new server under lock.
    assert!(reranker.rerank("which", documents(), 3).await.is_err());
    assert_eq!(starts.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn timeout_does_not_clear_replacement_server() {
    let slow_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/rerank"))
        .respond_with(Delayed)
        .mount(&slow_server)
        .await;
    let fast_server = rerank_server().await;
    let (_dir, gguf) = gguf();
    let (_other_dir, other_gguf) = self::gguf();
    let slow_starter = FakeStarter::at(&slow_server.uri());
    let fast_starter = FakeStarter::at(&fast_server.uri());

    let mut reranker = LlamaReranker::new(&gguf, slow_starter).expect("loopback client");
    reranker.request_timeout = Duration::from_millis(120);
    let reranker = Arc::new(reranker);

    let slow_call = {
        let reranker = Arc::clone(&reranker);
        tokio::spawn(async move { reranker.rerank("which", documents(), 3).await })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    reranker.serve_from(&other_gguf, fast_starter.clone()).await;
    reranker.rerank("which", documents(), 3).await.unwrap();

    assert!(slow_call.await.unwrap().is_err());
    assert!(
        reranker.server.lock().await.is_some(),
        "stale timeout must not clear replacement server"
    );
    assert!(reranker.is_available());
    assert_eq!(fast_starter.starts(), 1);
}

#[tokio::test]
async fn timeout_after_serve_from_before_new_server_starts_does_not_rest_new_model() {
    let slow_server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/rerank"))
        .respond_with(Delayed)
        .mount(&slow_server)
        .await;
    let fast_server = rerank_server().await;
    let (_dir, gguf) = gguf();
    let (_other_dir, other_gguf) = self::gguf();
    let slow_starter = FakeStarter::at(&slow_server.uri());
    let fast_starter = FakeStarter::at(&fast_server.uri());

    let mut reranker = LlamaReranker::new(&gguf, slow_starter).expect("loopback client");
    reranker.request_timeout = Duration::from_millis(80);
    let reranker = Arc::new(reranker);

    let slow_call = {
        let reranker = Arc::clone(&reranker);
        tokio::spawn(async move { reranker.rerank("which", documents(), 3).await })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    // Switch models without starting the replacement yet (`self.server` is `None`).
    reranker.serve_from(&other_gguf, fast_starter.clone()).await;

    assert!(slow_call.await.unwrap().is_err());
    assert!(
        reranker.is_available(),
        "stale timeout when server was cleared by serve_from must not rest the new model"
    );
    reranker.rerank("which", documents(), 3).await.unwrap();
    assert_eq!(fast_starter.starts(), 1);
}
