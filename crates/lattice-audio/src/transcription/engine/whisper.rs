//! On-device whisper transcription via candle.
//!
//! Model presence and location come from `DownloadedModelRepository`. Nothing
//! is loaded until the first `transcribe` call, and the model is dropped after
//! [`TRANSCRIPTION_IDLE_TTL`] of inactivity.
//!
//! Inference runs on `spawn_blocking` behind a semaphore of one: whisper is the
//! heaviest thing this process runs, and Metal can crash on parallel kernel
//! dispatch from multiple threads.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use candle_core::{Device, Tensor};
use candle_transformers::models::whisper::{quantized_model, Config};
use tokenizers::Tokenizer;
use tokio_util::sync::CancellationToken;
use tracing::info;

use crate::transcription::engine::audio_decode::{Mono16kStream, WHISPER_WINDOW_SAMPLES};
use lattice_core::application::ports::transcription_port::{
    ActiveTranscriptionModel, Transcript, TranscriptionPort,
};
use lattice_core::domain::repositories::DownloadedModelRepository;
use lattice_core::shared::error::AppError;
use lattice_core::shared::runtime::background::BackgroundTasks;
use lattice_core::shared::runtime::with_autorelease_pool;

mod decode;
mod load;

#[cfg(any(test, feature = "test-support"))]
use decode::transcribe_pcm;
use decode::{transcribe_stream, PcmWindowSource, SliceWindowSource};
use load::load_whisper;

/// How long a loaded model is kept resident after the last transcription.
pub const TRANSCRIPTION_IDLE_TTL: Duration = Duration::from_secs(300);

/// Threads one transcription runs on. Past this they only wait for each other:
/// each step takes as long as its slowest thread, and a busy machine has one.
const INFERENCE_THREADS: usize = 4;

/// Recommended environment variables for launchers or child processes running
/// Candle whisper inference.
///
/// Candle reads `CANDLE_NUM_THREADS` (to bound its internal elementwise pool)
/// and `CANDLE_DEQUANTIZE_ALL` (on `x86_64` without AVX2, where scalar q8
/// kernels are much slower than f32) exclusively from process environment
/// variables. Mutating the process environment at runtime via
/// `std::env::set_var` is undefined behavior once threads exist (and `unsafe`
/// in Rust Edition 2024), so Lattice does not call `set_var` in production;
/// `WhisperTranscriptionService` already isolates its own Rayon work to
/// [`INFERENCE_THREADS`], and callers that spawn a dedicated process can apply
/// these variables before `exec`.
pub fn recommended_candle_env() -> Vec<(&'static str, &'static str)> {
    #[cfg(all(target_arch = "x86_64", not(target_feature = "avx2")))]
    {
        vec![("CANDLE_NUM_THREADS", "4"), ("CANDLE_DEQUANTIZE_ALL", "1")]
    }
    #[cfg(not(all(target_arch = "x86_64", not(target_feature = "avx2"))))]
    {
        vec![("CANDLE_NUM_THREADS", "4")]
    }
}

fn idle_expired(last_used: Instant, now: Instant, idle_ttl: Duration) -> bool {
    now.saturating_duration_since(last_used) >= idle_ttl
}

fn claim_idle_timer(active: &AtomicBool) -> bool {
    active
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

fn try_take_loaded(
    loaded: &parking_lot::Mutex<Option<LoadedWhisper>>,
) -> Option<Option<LoadedWhisper>> {
    Some(loaded.try_lock()?.take())
}

async fn wait_for_idle_permit(
    permits: Arc<tokio::sync::Semaphore>,
    last_used: Arc<parking_lot::Mutex<Instant>>,
    cancel: tokio_util::sync::CancellationToken,
    idle_ttl: Duration,
) -> Option<tokio::sync::OwnedSemaphorePermit> {
    loop {
        let deadline = *last_used.lock() + idle_ttl;
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return None,
            _ = tokio::time::sleep_until(deadline.into()) => {}
        }
        let permit = tokio::select! {
            biased;
            _ = cancel.cancelled() => return None,
            permit = Arc::clone(&permits).acquire_owned() => permit.ok()?,
        };
        if idle_expired(*last_used.lock(), Instant::now(), idle_ttl) {
            return Some(permit);
        }
        drop(permit);
    }
}

/// Mel bin count of the base/small models this engine supports.
const SUPPORTED_MEL_BINS: usize = 80;

/// Number of mel-filter coefficients per bin in `melfilters.bytes`.
const MEL_FILTER_WIDTH: usize = 201;

/// Where a downloaded transcription model lives.
#[derive(Debug, Clone)]
struct ResolvedModel {
    model_id: String,
    name: String,
    dir: PathBuf,
}

/// A loaded whisper model plus the token ids the decode loop needs.
struct LoadedWhisper {
    model_id: String,
    model: quantized_model::Whisper,
    tokenizer: Tokenizer,
    config: Config,
    mel_filters: Vec<f32>,
    device: Device,
    sot: u32,
    eot: u32,
    transcribe: u32,
    no_timestamps: u32,
    no_speech: u32,
    suppress: Tensor,
    /// `(token id, language tag)` pairs, empty for English-only models.
    language_tokens: Vec<(u32, String)>,
    /// How often the encoder has run, for the test that holds a clip to one pass.
    #[cfg(test)]
    encoder_passes: usize,
}

/// One decoding attempt over a single 30 s mel window.
struct DecodeResult {
    tokens: Vec<u32>,
    avg_logprob: f64,
    no_speech_prob: f64,
    compression_ratio: f64,
}

/// Whisper-backed implementation of [`TranscriptionPort`].
pub struct WhisperTranscriptionService {
    models: Arc<dyn DownloadedModelRepository>,
    /// Admission control: exactly one transcription at a time, waiting in
    /// async-land rather than occupying blocking-pool threads.
    permits: Arc<tokio::sync::Semaphore>,
    loaded: Arc<parking_lot::Mutex<Option<LoadedWhisper>>>,
    last_used: Arc<parking_lot::Mutex<Instant>>,
    idle_timer_active: Arc<AtomicBool>,
    /// Persistent Rayon pool built lazily on first transcription so we do not
    /// spawn and tear down OS threads on every utterance.
    inference_pool: Arc<std::sync::OnceLock<rayon::ThreadPool>>,
    /// Where the idle-unload timer runs, so shutdown stops it.
    background: Arc<BackgroundTasks>,
}

impl WhisperTranscriptionService {
    /// Build the service. Cheap: no file I/O, no model load.
    pub fn new(
        models: Arc<dyn DownloadedModelRepository>,
        background: Arc<BackgroundTasks>,
    ) -> Self {
        Self {
            models,
            background,
            permits: Arc::new(tokio::sync::Semaphore::new(1)),
            loaded: Arc::new(parking_lot::Mutex::new(None)),
            last_used: Arc::new(parking_lot::Mutex::new(Instant::now())),
            idle_timer_active: Arc::new(AtomicBool::new(false)),
            inference_pool: Arc::new(std::sync::OnceLock::new()),
        }
    }

    /// The transcription model = the most recently downloaded of our curated
    /// transcription entries.
    ///
    /// Repository Barrier: the repository answers both "do we have one?" and
    /// "where is it?" — never a filesystem walk. `is_downloaded` is checked
    /// first because `find_by_model_id` errors for an in-flight row whose
    /// `storage_path` is still NULL.
    async fn resolve_model(&self) -> Result<Option<ResolvedModel>, AppError> {
        let mut best: Option<(chrono::DateTime<chrono::Utc>, ResolvedModel)> = None;

        for meta in lattice_core::domain::models::curated::get_curated_transcription_models() {
            if !self.models.is_downloaded(&meta.id).await? {
                continue;
            }
            let Some(downloaded) = self.models.find_by_model_id(&meta.id).await? else {
                continue;
            };
            let Some(dir) = downloaded.location().enclosing_dir() else {
                continue;
            };

            let resolved = ResolvedModel {
                model_id: meta.id.clone(),
                name: downloaded.model_name().to_string(),
                dir,
            };
            let downloaded_at = *downloaded.downloaded_at();

            match &best {
                Some((at, _)) if *at >= downloaded_at => {}
                _ => best = Some((downloaded_at, resolved)),
            }
        }

        Ok(best.map(|(_, model)| model))
    }

    /// Keep one supervised timer alive while the model is loaded. It waits for
    /// the inference permit before inspecting the model, so it never blocks an
    /// async executor thread on the synchronous model mutex.
    fn schedule_idle_unload(&self) {
        if !claim_idle_timer(&self.idle_timer_active) {
            return;
        }
        let loaded = Arc::clone(&self.loaded);
        let last_used = Arc::clone(&self.last_used);
        let permits = Arc::clone(&self.permits);
        let idle_timer_active = Arc::clone(&self.idle_timer_active);
        let cancel = self.background.token();

        let task = async move {
            loop {
                let Some(permit) = wait_for_idle_permit(
                    Arc::clone(&permits),
                    Arc::clone(&last_used),
                    cancel.clone(),
                    TRANSCRIPTION_IDLE_TTL,
                )
                .await
                else {
                    idle_timer_active.store(false, Ordering::Release);
                    return;
                };
                // The semaphore guarantees inference is not holding this lock;
                // try_lock keeps this task nonblocking even if another short
                // model-management operation owns it.
                let model = match try_take_loaded(&loaded) {
                    None => {
                        drop(permit);
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        continue;
                    }
                    Some(None) => {
                        // Inference may have failed while loading the model.
                        // There is nothing to unload, and the next request
                        // will start a fresh timer after it obtains the permit.
                        idle_timer_active.store(false, Ordering::Release);
                        drop(permit);
                        return;
                    }
                    Some(Some(model)) => model,
                };
                // Tensor destruction can be expensive; keep it off the async
                // executor just like model loading and inference.
                idle_timer_active.store(false, Ordering::Release);
                let _ = tokio::task::spawn_blocking(move || {
                    info!(
                        model_id = %model.model_id,
                        "transcription model unloaded after idle"
                    );
                    drop(model);
                })
                .await;
                drop(permit);
                return;
            }
        };
        if self.background.spawn(task).is_none() {
            self.idle_timer_active.store(false, Ordering::Release);
        }
    }
}

/// The 80-bin mel filterbank, vendored from candle
/// (`candle-examples/examples/whisper/melfilters.bytes`, MIT).
///
/// This is a constant of the whisper architecture, identical for every 80-mel
/// model — not a per-model artifact. Bundling it means the catalog does not
/// have to ship the same 64 KB table alongside every entry, and a model whose
/// repo omits it still loads.
const BUNDLED_MEL_FILTERS_80: &[u8] = include_bytes!("melfilters.bytes");

impl PcmWindowSource for Mono16kStream {
    fn next_window(&mut self) -> Result<Option<Vec<f32>>, AppError> {
        Mono16kStream::next_window(self, WHISPER_WINDOW_SAMPLES)
    }

    fn duration_ms(&self) -> u64 {
        self.total_duration_ms()
    }
}

/// Cancels `token` if the async caller drops the transcription future early,
/// signalling the blocking Whisper worker to stop between windows/steps.
struct CancelOnDrop(CancellationToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

#[derive(Clone)]
struct CancelScope {
    caller: CancellationToken,
    background: CancellationToken,
    dropped: CancellationToken,
}

impl CancelScope {
    fn new(caller: CancellationToken, background: CancellationToken) -> (Self, CancelOnDrop) {
        let dropped = CancellationToken::new();
        let guard = CancelOnDrop(dropped.clone());
        (
            Self {
                caller,
                background,
                dropped,
            },
            guard,
        )
    }

    fn is_cancelled(&self) -> bool {
        self.caller.is_cancelled() || self.background.is_cancelled() || self.dropped.is_cancelled()
    }

    async fn cancelled(&self) {
        tokio::select! {
            () = self.caller.cancelled() => {}
            () = self.background.cancelled() => {}
            () = self.dropped.cancelled() => {}
        }
    }
}

impl WhisperTranscriptionService {
    /// Streams bounded 30-second PCM windows from `open_source` on a blocking
    /// thread while observing cooperative cancellation from `cancel`, app
    /// shutdown (`self.background`), or dropping the async future.
    async fn run<S, F>(
        &self,
        cancel: CancellationToken,
        open_source: F,
    ) -> Result<Transcript, AppError>
    where
        S: PcmWindowSource + 'static,
        F: FnOnce() -> Result<S, AppError> + Send + 'static,
    {
        let (scope, _cancel_on_drop) = CancelScope::new(cancel, self.background.token());
        if scope.is_cancelled() {
            return Err(AppError::Cancelled("Transcription cancelled".to_string()));
        }

        let Some(resolved) = self.resolve_model().await? else {
            return Err(AppError::ServiceNotAvailable(
                "No transcription model is downloaded.".to_string(),
            ));
        };

        if scope.is_cancelled() {
            return Err(AppError::Cancelled("Transcription cancelled".to_string()));
        }

        let permit = tokio::select! {
            biased;
            () = scope.cancelled() => {
                return Err(AppError::Cancelled("Transcription cancelled".to_string()));
            }
            acquired = self.permits.clone().acquire_owned() => {
                acquired.map_err(|e| AppError::InternalError(format!("transcription queue closed: {e}")))?
            }
        };

        let loaded_slot = Arc::clone(&self.loaded);
        let last_used = Arc::clone(&self.last_used);
        let inference_pool = Arc::clone(&self.inference_pool);
        self.schedule_idle_unload();

        let worker_scope = scope.clone();
        let outcome = tokio::task::spawn_blocking(move || -> Result<Transcript, AppError> {
            // The blocking child owns the permit. Dropping the async caller
            // cannot release inference admission while this closure still
            // holds the model lock, while `_cancel_on_drop` tells the decode
            // loop to stop cooperatively at the next window/token boundary.
            let _permit = permit;
            with_autorelease_pool(move || -> Result<Transcript, AppError> {
                if worker_scope.is_cancelled() {
                    return Err(AppError::Cancelled("Transcription cancelled".to_string()));
                }

                let mut source = open_source()?;

                if worker_scope.is_cancelled() {
                    return Err(AppError::Cancelled("Transcription cancelled".to_string()));
                }

                let mut guard = loaded_slot.lock();
                let needs_load = guard
                    .as_ref()
                    .is_none_or(|loaded| loaded.model_id != resolved.model_id);
                if needs_load {
                    // Release the previous model's weights/Metal buffers before
                    // allocating the replacement so model switches do not double
                    // peak memory usage.
                    *guard = None;
                    *guard = Some(load_whisper(&resolved)?);
                }
                let loaded = guard.as_mut().ok_or_else(|| {
                    AppError::ModelLoadFailed("transcription model was not loaded".to_string())
                })?;

                let threads = if let Some(pool) = inference_pool.get() {
                    pool
                } else {
                    let built = rayon::ThreadPoolBuilder::new()
                        .num_threads(INFERENCE_THREADS)
                        .build()
                        .map_err(|e| {
                            AppError::Other(format!("transcription threads failed: {e}"))
                        })?;
                    let _ = inference_pool.set(built);
                    inference_pool.get().ok_or_else(|| {
                        AppError::Other("transcription thread pool failed to initialize".into())
                    })?
                };
                let is_cancelled = || worker_scope.is_cancelled();
                let (segments, language) =
                    transcribe_stream(loaded, &mut source, Some(threads), &is_cancelled)?;
                *last_used.lock() = Instant::now();

                Ok(Transcript {
                    segments,
                    language,
                    duration_ms: source.duration_ms(),
                })
            })
        })
        .await
        .map_err(|e| AppError::InternalError(format!("transcription task failed: {e}")))?;

        outcome
    }
}

#[async_trait]
impl TranscriptionPort for WhisperTranscriptionService {
    async fn transcribe(&self, audio: &Path) -> Result<Transcript, AppError> {
        self.transcribe_cancellable(audio, CancellationToken::new())
            .await
    }

    async fn transcribe_cancellable(
        &self,
        audio: &Path,
        cancel: CancellationToken,
    ) -> Result<Transcript, AppError> {
        let path = audio.to_path_buf();
        self.run(cancel, move || Mono16kStream::open(&path)).await
    }

    async fn transcribe_samples(&self, samples: Vec<f32>) -> Result<Transcript, AppError> {
        self.run(CancellationToken::new(), move || {
            Ok(SliceWindowSource::new(samples))
        })
        .await
    }

    async fn is_ready(&self) -> Result<bool, AppError> {
        Ok(self.resolve_model().await?.is_some())
    }

    async fn active_model(&self) -> Result<Option<ActiveTranscriptionModel>, AppError> {
        Ok(self
            .resolve_model()
            .await?
            .map(|model| ActiveTranscriptionModel {
                model_id: model.model_id,
                name: model.name,
            }))
    }
}

#[cfg(test)]
mod tests_e2e;

#[cfg(test)]
mod tests;

/// Test-only [`TranscriptionPort`] that loads a Whisper model straight from a
/// directory without going through `DownloadedModelRepository`.
#[cfg(any(test, feature = "test-support"))]
pub fn direct_whisper_port(dir: PathBuf) -> Arc<dyn TranscriptionPort> {
    struct DirectWhisperPort {
        dir: PathBuf,
    }

    #[async_trait]
    impl TranscriptionPort for DirectWhisperPort {
        async fn transcribe(&self, audio: &Path) -> Result<Transcript, AppError> {
            let resolved = ResolvedModel {
                model_id: "e2e-whisper".to_string(),
                name: "e2e-whisper".to_string(),
                dir: self.dir.clone(),
            };
            let mut loaded = load_whisper(&resolved)?;
            let mut stream = Mono16kStream::open(audio)?;
            let (segments, language) =
                transcribe_stream(&mut loaded, &mut stream, None, &|| false)?;
            Ok(Transcript {
                segments,
                language,
                duration_ms: stream.total_duration_ms(),
            })
        }

        async fn transcribe_samples(&self, samples: Vec<f32>) -> Result<Transcript, AppError> {
            let resolved = ResolvedModel {
                model_id: "e2e-whisper".to_string(),
                name: "e2e-whisper".to_string(),
                dir: self.dir.clone(),
            };
            let mut loaded = load_whisper(&resolved)?;
            let duration_ms = samples.len() as u64 * 1_000 / 16_000;
            let (segments, language) = transcribe_pcm(&mut loaded, &samples)?;
            Ok(Transcript {
                segments,
                language,
                duration_ms,
            })
        }

        async fn is_ready(&self) -> Result<bool, AppError> {
            Ok(true)
        }

        async fn active_model(&self) -> Result<Option<ActiveTranscriptionModel>, AppError> {
            Ok(Some(ActiveTranscriptionModel {
                model_id: "whisper-e2e".to_string(),
                name: "Whisper (e2e)".to_string(),
            }))
        }
    }

    Arc::new(DirectWhisperPort { dir })
}
