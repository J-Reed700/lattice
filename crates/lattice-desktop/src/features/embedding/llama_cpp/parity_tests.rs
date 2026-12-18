//! The parity contract, live: llama-server's vectors of the reference set
//! against the vectors Candle wrote for it before Candle was removed. Ignored
//! by default; run on every sidecar bump and every curated GGUF pin change.
//!
//! ```text
//! LATTICE_EMBED_GGUF=/path/to/Qwen3-Embedding-0.6B-f16.gguf \
//!   cargo test --lib embedding_parity -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `LATTICE_LLAMA_SERVER` names another binary than the bundled one;
//! `LATTICE_EMBED_FLASH_ATTN=off` compares flash attention off against the
//! default `auto`.

use super::*;
use crate::features::llm::engine::gguf_metadata::read_model_info;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

/// The contract (design §5.3): every pair at least this similar.
const MIN_COSINE: f32 = 0.9999;
/// Batches as the passage index sends them.
const BATCH: usize = 16;
const REFERENCE_FILES: [&str; 2] = ["candle-metal-f16.f32", "candle-cpu-f32.f32"];

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var(name).unwrap_or_else(|_| panic!("set {name}")))
}

/// The bundled build for this platform, as `binaries/` holds it.
fn bundled_binary() -> PathBuf {
    let triple = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        "aarch64-apple-darwin"
    } else if cfg!(target_os = "macos") {
        "x86_64-apple-darwin"
    } else if cfg!(target_os = "windows") {
        "x86_64-pc-windows-msvc.exe"
    } else {
        "x86_64-unknown-linux-gnu"
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("binaries")
        .join(format!("lattice-llama-server-{triple}"))
}

/// A llama-server this test spawned with the embedding flags of design §5.1,
/// killed on drop.
pub(super) struct LiveServer {
    child: Arc<parking_lot::Mutex<Child>>,
    pub(super) server: Arc<RunningLlamaServer>,
}

impl LiveServer {
    /// Serve `gguf` with `slots` slots of `window` tokens each, every layer
    /// offloaded, once `/health` answers.
    pub(super) async fn start(gguf: &Path, slots: u32, window: u32) -> Self {
        let binary = std::env::var_os("LATTICE_LLAMA_SERVER")
            .map(PathBuf::from)
            .unwrap_or_else(bundled_binary);
        let flash_attn =
            std::env::var("LATTICE_EMBED_FLASH_ATTN").unwrap_or_else(|_| "auto".to_owned());
        let port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };
        let key = "parity-test-key";
        let child = Command::new(&binary)
            .args(["-m", &gguf.to_string_lossy(), "--embedding"])
            .args(["-c", &(slots * window).to_string()])
            .args(["-np", &slots.to_string()])
            .args(["-b", &window.to_string(), "-ub", &window.to_string()])
            .args(["-ngl", "99", "-fa", &flash_attn])
            .args([
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--no-webui",
            ])
            .env("LLAMA_API_KEY", key)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("{} did not spawn: {e}", binary.display()));
        let child = Arc::new(parking_lot::Mutex::new(child));
        let endpoint = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::new();
        loop {
            if let Some(status) = child.lock().try_wait().unwrap() {
                panic!("llama-server exited before it was ready: {status}");
            }
            let health = http
                .get(format!("{endpoint}/health"))
                .bearer_auth(key)
                .send()
                .await;
            if health.is_ok_and(|response| response.status().is_success()) {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        let watched = Arc::clone(&child);
        let server = Arc::new(RunningLlamaServer::new(
            endpoint,
            key,
            None,
            Arc::new(move || matches!(watched.lock().try_wait(), Ok(None))),
        ));
        Self { child, server }
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        let mut child = self.child.lock();
        let _ = child.kill();
        let _ = child.wait();
    }
}

/// The facts of the model at `gguf`, from its header.
pub(super) async fn live_facts(gguf: &Path) -> EmbeddingModelFacts {
    let info = read_model_info(gguf).expect("a readable GGUF header");
    let header = EmbeddingHeader {
        architecture: info.architecture,
        trained_tokens: info.trained_context_length,
        dimension: info.shape.embedding_length,
        pooling_type: info.pooling_type,
        file_type: info.file_type,
    };
    let identity = crate::infrastructure::ml::artifact_identity::compute(gguf).unwrap();
    EmbeddingModelFacts::from_header(header, identity, "parity").unwrap()
}

#[derive(serde::Deserialize)]
struct Passage {
    text: String,
    tokens: usize,
}

fn rows(path: &Path, width: usize) -> Vec<Vec<f32>> {
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(
        bytes.len() % (width * 4),
        0,
        "{} is not whole rows",
        path.display()
    );
    bytes
        .chunks_exact(width * 4)
        .map(|row| {
            row.as_chunks::<4>()
                .0
                .iter()
                .map(|f| f32::from_le_bytes(*f))
                .collect()
        })
        .collect()
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let dot: f32 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f32]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
    dot / (norm(a) * norm(b))
}

/// The passage each query ranks first.
fn top_ones(queries: &[Vec<f32>], passages: &[Vec<f32>]) -> Vec<usize> {
    queries
        .iter()
        .map(|query| {
            passages
                .iter()
                .enumerate()
                .map(|(i, passage)| (i, cosine(query, passage)))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(i, _)| i)
                .unwrap()
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires LATTICE_EMBED_GGUF and a runnable llama-server"]
async fn embedding_parity_with_the_candle_reference() {
    let gguf = env_path("LATTICE_EMBED_GGUF");
    let reference = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evals/embedding/reference/qwen3-embedding-0.6b");
    let passages: Vec<Passage> =
        serde_json::from_slice(&std::fs::read(reference.join("passages.json")).unwrap()).unwrap();
    let queries: Vec<String> =
        serde_json::from_slice(&std::fs::read(reference.join("queries.json")).unwrap()).unwrap();

    let facts = live_facts(&gguf).await;
    let live = LiveServer::start(&gguf, SERVER_SLOTS, facts.window_tokens()).await;
    let prefixes = resolve_prefixes("qwen3-embedding-0.6b", &facts.architecture);
    let service = LlamaEmbeddingService::connect(Arc::clone(&live.server), facts, prefixes)
        .expect("loopback client");

    // The server counts the tokens the chunker sized each passage with.
    for (i, passage) in passages.iter().enumerate() {
        let input = prefixes.document_input(&passage.text).into_owned();
        let embedded = client::embed(&service.http, &live.server, &[input])
            .await
            .unwrap();
        assert_eq!(
            embedded.prompt_tokens as usize, passage.tokens,
            "passage {i}: server and chunker disagree about its length"
        );
    }

    let texts: Vec<String> = passages.iter().map(|p| p.text.clone()).collect();
    let mut vectors = Vec::with_capacity(texts.len() + queries.len());
    for batch in texts.chunks(BATCH) {
        vectors.extend(service.embed_batch(batch).await.unwrap());
    }
    for query in &queries {
        vectors.push(service.embed_query(query).await.unwrap());
    }

    let mut compared = 0;
    for file in REFERENCE_FILES {
        let path = reference.join(file);
        if !path.exists() {
            println!("{file}: absent, skipped");
            continue;
        }
        let expected = rows(&path, service.dimension());
        assert_eq!(expected.len(), vectors.len(), "{file}: rows");
        let cosines: Vec<f32> = vectors
            .iter()
            .zip(&expected)
            .map(|(a, b)| cosine(a, b))
            .collect();
        let (worst, min) = cosines
            .iter()
            .copied()
            .enumerate()
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        let split = passages.len();
        let ours = top_ones(&vectors[split..], &vectors[..split]);
        let theirs = top_ones(&expected[split..], &expected[..split]);
        let agree = ours.iter().zip(&theirs).filter(|(a, b)| a == b).count();
        println!(
            "{file}: cosine min {min:.6} (row {worst}), top-1 agreement {agree}/{}",
            queries.len()
        );
        assert!(min >= MIN_COSINE, "{file}: row {worst} has cosine {min}");
        assert_eq!(agree, queries.len(), "{file}: top-1 disagrees");
        compared += 1;
    }
    assert!(
        compared > 0,
        "no reference vectors under {}",
        reference.display()
    );
}

#[tokio::test]
#[ignore = "requires LATTICE_EMBED_GGUF and a runnable llama-server"]
async fn the_splitters_count_is_the_count_the_server_embeds() {
    let gguf = env_path("LATTICE_EMBED_GGUF");
    let facts = live_facts(&gguf).await;
    let live = LiveServer::start(&gguf, SERVER_SLOTS, facts.window_tokens()).await;
    let prefixes = resolve_prefixes("qwen3-embedding-0.6b", &facts.architecture);
    let service = LlamaEmbeddingService::connect(Arc::clone(&live.server), facts, prefixes)
        .expect("loopback client");

    let texts = [
        "The quick brown fox jumps over the lazy dog, twice.".to_owned(),
        "これは日本語のテキストです。句読点で区切ります。".to_owned(),
        "Launch day 🚀🎉 went well 🧪 for everyone 👩\u{200d}💻.".to_owned(),
        "cafe\u{301} resume\u{301} naive\u{301} ".repeat(8),
        "A sentence with <|endoftext|> in the middle of it.".to_owned(),
    ];
    for text in &texts {
        let counted = TokenCounter::count(&service, text).await;
        let embedded = client::embed(&service.http, &live.server, std::slice::from_ref(text)).await;
        assert!(counted.is_ok(), "{text:?}: {counted:?}");
        assert!(embedded.is_ok(), "{text:?}: {embedded:?}");
        assert_eq!(
            counted.ok(),
            embedded.ok().map(|e| e.prompt_tokens as usize),
            "{text:?}: the splitter and the server disagree about its length"
        );
    }

    let raw: serde_json::Value = service
        .http
        .post(format!("{}/tokenize", live.server.endpoint()))
        .bearer_auth(live.server.api_token())
        .json(&serde_json::json!({
            "content": "",
            "add_special": true,
            "parse_special": true
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let special = raw["tokens"].as_array().map(Vec::len);
    let counted = TokenCounter::count(&service, "").await;
    assert!(special.is_some(), "{raw}");
    assert_eq!(
        counted.ok(),
        special,
        "an empty prefix still counts the model's special tokens"
    );
}
