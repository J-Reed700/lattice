//! Embeddings served by the bundled llama-server.
//!
//! [`LlamaEmbeddingService`] is the app's `EmbeddingPort`: it splits text by
//! the counts of the server that embeds it (`/tokenize`), prefixes it as the
//! model's family was trained, and sends each batch as one `/v1/embeddings`
//! request. It knows the server only as a [`RunningLlamaServer`]; starting
//! one is the composition root's job, through an [`EmbeddingServerStarter`].

mod client;
mod facts;
mod identity;
mod launch;

use std::num::NonZeroUsize;
use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use lattice_core::application::ports::embedding_port::EmbeddingTextChunk;
use lattice_core::application::ports::EmbeddingPort;
use lattice_core::domain::models::downloaded::{DownloadedModel, ModelLocation};
use lattice_core::domain::value_objects::ArtifactIdentity;
use lattice_core::shared::error::{AppError, Result};
use lru::LruCache;

use crate::embedding::input_policy::{InputPolicy, TokenCounter};
use crate::embedding::prefixes::EmbeddingPrefixes;
use crate::llama_server::{RunningLlamaServer, ServerTokenizer};

pub use facts::{EmbeddingHeader, EmbeddingModelFacts, Pooling};
pub use identity::{resolve_prefixes, space_identity};
pub use launch::{EmbeddingLaunch, EmbeddingServerStarter, EmbeddingWork, SERVER_SLOTS};

use lattice_core::shared::error::WithCauses;

/// Queries remembered per service. A query is embedded on every search and
/// the same few recur; documents are embedded once and never cached.
const QUERY_CACHE_CAPACITY: usize = 256;

/// Passages a request needs to count as indexing: a full batch of the passage
/// index, which off the GPU takes about as long as a chat model takes to load.
/// The passage index is only a dev-dependency of this crate, so a test holds
/// this equal to its `BATCH_SIZE`.
const INDEXING_PASSAGES: usize = 16;

/// Minimum wait before retrying a GPU move after an indexing batch could not
/// seat the embedding server on the GPU, avoiding repeated admission probes and
/// GGUF header reads on every 16-passage batch while the GPU is full.
const MOVE_TO_GPU_RETRY_BACKOFF: std::time::Duration = std::time::Duration::from_secs(30);

/// How a dead server is brought back: the starter that started it and what
/// it was started for. Only a service that started its own server has one.
struct Restart {
    starter: Arc<dyn EmbeddingServerStarter>,
    launch: EmbeddingLaunch,
    /// Held while one caller restarts, so concurrent failures restart once.
    gate: tokio::sync::Mutex<()>,
    /// Earliest time `move_to_gpu` may probe GPU admission again after staying
    /// off-GPU or failing to move.
    next_gpu_move_attempt: parking_lot::Mutex<Option<std::time::Instant>>,
}

/// The server the service talks to now, and the tokenizer that counts on
/// it. A start or restart replaces both at once.
struct Live {
    process: Arc<RunningLlamaServer>,
    tokenizer: ServerTokenizer,
}

impl Live {
    fn new(http: &reqwest::Client, process: Arc<RunningLlamaServer>) -> Arc<Self> {
        let tokenizer = ServerTokenizer::whole_inputs(http.clone(), &process);
        Arc::new(Self { process, tokenizer })
    }
}

/// An embedding model on a llama-server.
pub struct LlamaEmbeddingService {
    live: parking_lot::Mutex<Arc<Live>>,
    restart: Option<Restart>,
    http: reqwest::Client,
    facts: EmbeddingModelFacts,
    policy: InputPolicy,
    prefixes: &'static EmbeddingPrefixes,
    /// One permit per server slot: a batch takes one for its request.
    slots: tokio::sync::Semaphore,
    query_cache: parking_lot::Mutex<LruCache<String, Arc<Vec<f32>>>>,
}

impl LlamaEmbeddingService {
    /// A service over `server`, which something else started and keeps
    /// running. Knows nothing of processes: a dead server is an error.
    pub fn connect(
        server: Arc<RunningLlamaServer>,
        facts: EmbeddingModelFacts,
        prefixes: &'static EmbeddingPrefixes,
    ) -> Result<Self> {
        let http = lattice_core::shared::http::loopback_client_builder()
            .connect_timeout(std::time::Duration::from_secs(10))
            .build()
            .map_err(|e| {
                AppError::ModelLoadFailed(format!("No HTTP client: {}", WithCauses(&e)))
            })?;
        let policy = InputPolicy::new(facts.window_tokens() as usize)?;
        Ok(Self {
            live: parking_lot::Mutex::new(Live::new(&http, server)),
            restart: None,
            http,
            facts,
            policy,
            prefixes,
            slots: tokio::sync::Semaphore::new(SERVER_SLOTS as usize),
            query_cache: parking_lot::Mutex::new(LruCache::new(
                NonZeroUsize::new(QUERY_CACHE_CAPACITY).unwrap_or(NonZeroUsize::MIN),
            )),
        })
    }

    /// Read `model`'s header, start its server through `starter`, and
    /// connect. `identity` is the SHA-256 of its GGUF.
    pub async fn start(
        starter: Arc<dyn EmbeddingServerStarter>,
        model: &DownloadedModel,
        identity: ArtifactIdentity,
    ) -> Result<Self> {
        let ModelLocation::LocalFile { path: gguf } = model.location() else {
            return Err(AppError::ModelLoadFailed(format!(
                "{} is not a GGUF file; embeddings are served from one",
                model.model_name()
            )));
        };
        Self::start_gguf(
            starter,
            gguf,
            model.model_name(),
            model.model_id(),
            identity,
        )
        .await
    }

    /// [`Self::start`] for the GGUF at `gguf` rather than a model row. `name`
    /// is what errors and logs call it; `model_ref` (a catalog id, repo id or
    /// file name) picks its family's prefixes.
    pub async fn start_gguf(
        starter: Arc<dyn EmbeddingServerStarter>,
        gguf: &Path,
        name: &str,
        model_ref: &str,
        identity: ArtifactIdentity,
    ) -> Result<Self> {
        let header = starter.header(gguf).await.ok_or_else(|| {
            AppError::ModelLoadFailed(format!(
                "The GGUF header of {name} cannot be read: {}",
                gguf.display()
            ))
        })?;
        let file_type = header.file_type;
        let facts = EmbeddingModelFacts::from_header(header, identity, name)?;
        let prefixes = resolve_prefixes(model_ref, &facts.architecture);
        let launch = EmbeddingLaunch::new(gguf.to_path_buf(), &facts, starter.accelerated().await);
        tracing::info!(
            model = %facts.display_name,
            architecture = %facts.architecture,
            dimension = facts.dimension,
            pooling = ?facts.pooling,
            file_type,
            window = launch.window_tokens,
            slots = launch.slots,
            gpu = launch.gpu,
            prefixes = prefixes.id,
            "embedding.server.starting"
        );
        let server = starter.start(&launch).await?;
        let mut service = Self::connect(server, facts, prefixes)?;
        service.slots = tokio::sync::Semaphore::new(launch.slots as usize);
        service.restart = Some(Restart {
            starter,
            launch,
            gate: tokio::sync::Mutex::new(()),
            next_gpu_move_attempt: parking_lot::Mutex::new(None),
        });
        Ok(service)
    }

    /// What the header and identity say about the model.
    pub fn facts(&self) -> &EmbeddingModelFacts {
        &self.facts
    }

    /// Requests in flight to its server now.
    pub fn in_flight(&self) -> u32 {
        self.current().process.in_flight()
    }

    /// GPU memory its server holds; `None` on the CPU.
    pub fn gpu_bytes(&self) -> Option<u64> {
        self.current().process.gpu_bytes()
    }

    fn current(&self) -> Arc<Live> {
        Arc::clone(&self.live.lock())
    }

    /// Vectors for `inputs`, already prefixed, in input order. A server whose
    /// process died is started again once, for `work`, and the batch sent once
    /// more; an answer from a live server is final.
    async fn embed_inputs(&self, inputs: &[String], work: EmbeddingWork) -> Result<Vec<Vec<f32>>> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let _slot = self
            .slots
            .acquire()
            .await
            .map_err(|e| AppError::InternalError(format!("Embedding slots closed: {e}")))?;
        let embedded = self
            .on_server(work, |live| async move {
                client::embed(&self.http, &live.process, inputs).await
            })
            .await?;
        self.checked(embedded)
    }

    /// `call` on the running server. A call that fails while the server's
    /// process is dead starts the server again once, for `work`, and is made
    /// once more; any other failure, and any answer, is final.
    async fn on_server<T, F, Fut>(&self, work: EmbeddingWork, call: F) -> Result<T>
    where
        F: Fn(Arc<Live>) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let live = self.current();
        let error = match call(Arc::clone(&live)).await {
            Ok(answer) => return Ok(answer),
            Err(error) => error,
        };
        let restart = match &self.restart {
            Some(restart) if !live.process.alive() => restart,
            _ => return Err(error),
        };
        tracing::warn!(endpoint = live.process.endpoint(), %error, "embedding.server.died; starting it again");
        let live = self.restarted(restart, &live, work).await?;
        match call(Arc::clone(&live)).await {
            Err(error) if !live.process.alive() => Err(AppError::EmbeddingFailed {
                reason: format!(
                    "The embedding server was started again after its process died, and failed again: {error}"
                ),
            }),
            answer => answer,
        }
    }

    /// A running server in place of `dead`: the one another caller already
    /// started, or a new one from the starter, which admits it and walks the
    /// sidecar's fallback ladder as any start does.
    async fn restarted(
        &self,
        restart: &Restart,
        dead: &Arc<Live>,
        work: EmbeddingWork,
    ) -> Result<Arc<Live>> {
        let _gate = restart.gate.lock().await;
        let current = self.current();
        if !Arc::ptr_eq(&current, dead) && current.process.alive() {
            return Ok(current);
        }
        let server = restart
            .starter
            .start(&restart.launch.for_work(work))
            .await?;
        let live = Live::new(&self.http, server);
        *self.live.lock() = Arc::clone(&live);
        *restart.next_gpu_move_attempt.lock() = None;
        Ok(live)
    }

    /// Bring a server that was kept off the GPU onto it for indexing, when the
    /// GPU has room for it by now. One that stays off keeps serving, as does
    /// the one running if the start fails; a dead one is `embed_inputs`' to
    /// bring back.
    async fn move_to_gpu(&self, restart: &Restart) {
        let off_the_gpu = || {
            let live = self.current();
            live.process.alive() && live.process.gpu_bytes().is_none()
        };
        let retry_blocked = || {
            restart
                .next_gpu_move_attempt
                .lock()
                .is_some_and(|until| std::time::Instant::now() < until)
        };
        if !restart.launch.gpu || !off_the_gpu() || retry_blocked() {
            return;
        }
        let _gate = restart.gate.lock().await;
        if !off_the_gpu() || retry_blocked() {
            return;
        }
        let launch = restart.launch.for_work(EmbeddingWork::Indexing);
        match restart.starter.start(&launch).await {
            Ok(server) => {
                let stayed_off_gpu = server.gpu_bytes().is_none();
                {
                    let mut live = self.live.lock();
                    // Preserve `Live` (and its `ServerTokenizer` cache) when
                    // the starter returned the exact same running server handle.
                    if !Arc::ptr_eq(&live.process, &server) {
                        *live = Live::new(&self.http, server);
                    }
                }
                if stayed_off_gpu {
                    *restart.next_gpu_move_attempt.lock() =
                        Some(std::time::Instant::now() + MOVE_TO_GPU_RETRY_BACKOFF);
                } else {
                    *restart.next_gpu_move_attempt.lock() = None;
                }
            }
            Err(error) => {
                *restart.next_gpu_move_attempt.lock() =
                    Some(std::time::Instant::now() + MOVE_TO_GPU_RETRY_BACKOFF);
                tracing::warn!(%error, "embedding.server.move_to_gpu_failed");
            }
        }
    }

    /// The vectors of `embedded`, once each is as wide as the header said.
    /// The tokens the server counted are logged for pace diagnostics.
    fn checked(&self, embedded: client::Embedded) -> Result<Vec<Vec<f32>>> {
        let vectors = embedded.vectors;
        tracing::debug!(
            inputs = vectors.len(),
            prompt_tokens = embedded.prompt_tokens,
            "embedding.request"
        );
        if let Some(vector) = vectors.iter().find(|v| v.len() != self.facts.dimension) {
            return Err(AppError::EmbeddingFailed {
                reason: format!(
                    "{}'s header says its vectors have {} dimensions; the server returned {}",
                    self.facts.display_name,
                    self.facts.dimension,
                    vector.len()
                ),
            });
        }
        Ok(vectors)
    }

    fn as_documents(&self, texts: &[String]) -> Result<Vec<String>> {
        texts
            .iter()
            .map(|text| {
                refuse_empty(text)?;
                Ok(self.prefixes.document_input(text).into_owned())
            })
            .collect()
    }
}

fn refuse_empty(text: &str) -> Result<()> {
    if text.is_empty() {
        return Err(AppError::InvalidInput("Cannot embed empty text".into()));
    }
    Ok(())
}

#[async_trait]
impl TokenCounter for LlamaEmbeddingService {
    async fn count(&self, text: &str) -> Result<usize> {
        self.on_server(EmbeddingWork::Light, |live| async move {
            let _in_flight = live.process.request();
            live.tokenizer.count(text).await
        })
        .await
    }
}

#[async_trait]
impl EmbeddingPort for LlamaEmbeddingService {
    async fn embed_single(&self, text: &str) -> Result<Vec<f32>> {
        let mut vectors = self
            .embed_inputs(
                &self.as_documents(&[text.to_owned()])?,
                EmbeddingWork::Light,
            )
            .await?;
        vectors.pop().ok_or_else(|| AppError::EmbeddingFailed {
            reason: "The embedding server returned no vector".into(),
        })
    }

    async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        refuse_empty(text)?;
        let query = self.prefixes.query_input(text).into_owned();
        if let Some(cached) = self.query_cache.lock().get(&query).map(Arc::clone) {
            return Ok(Vec::clone(&cached));
        }
        let vector = self
            .embed_inputs(std::slice::from_ref(&query), EmbeddingWork::Light)
            .await?
            .pop()
            .ok_or_else(|| AppError::EmbeddingFailed {
                reason: "The embedding server returned no vector".into(),
            })?;
        let vector = Arc::new(vector);
        self.query_cache.lock().put(query, Arc::clone(&vector));
        Ok(Vec::clone(&vector))
    }

    async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        let inputs = self.as_documents(texts)?;
        if inputs.len() < INDEXING_PASSAGES {
            return self.embed_inputs(&inputs, EmbeddingWork::Light).await;
        }
        if let Some(restart) = &self.restart {
            self.move_to_gpu(restart).await;
        }
        self.embed_inputs(&inputs, EmbeddingWork::Indexing).await
    }

    async fn split_text(&self, text: &str, prefix: &str) -> Result<Vec<EmbeddingTextChunk>> {
        // The model's document prefix is part of every passage sent, so the
        // splitter measures it against the window too, outside the chunker's
        // context prefix, in the order `embed_batch` builds.
        if self.prefixes.document.is_empty() {
            return self.policy.split(self, text, prefix).await;
        }
        self.policy
            .split(self, text, &format!("{}{prefix}", self.prefixes.document))
            .await
    }

    async fn window_parts(&self, text: &str) -> Result<Vec<EmbeddingTextChunk>> {
        if text.is_empty() {
            return Ok(Vec::new());
        }
        let tokens = TokenCounter::count(self, &self.prefixes.document_input(text)).await?;
        if tokens > self.policy.max_tokens {
            return self.split_text(text, "").await;
        }
        Ok(vec![EmbeddingTextChunk {
            text: text.to_owned(),
            start: 0,
            end: text.len(),
            token_count: tokens,
        }])
    }

    fn model_identity(&self) -> String {
        space_identity(&self.facts.identity, self.prefixes)
    }

    fn dimension(&self) -> usize {
        self.facts.dimension
    }

    async fn is_ready(&self) -> Result<bool> {
        Ok(self.current().process.alive())
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod parity_tests;

#[cfg(test)]
mod throughput_bench;
