use super::decode::{argmax, compression_ratio, run_window_loop, PcmWindowSource};
use super::*;
use crate::transcription::engine::audio_decode::{TARGET_SAMPLE_RATE, WHISPER_WINDOW_SAMPLES};
use candle_transformers::models::whisper;
use lattice_core::domain::models::downloaded::DownloadedModel;
use lattice_core::shared::error::Result as AppResult;

// `prefer_float_weights()` and `limit_candle_threads()` set process-wide
// environment variables, so each is tested in an integration binary of its own
// (`tests/candle_float_weights.rs`, x86 only, and `tests/candle_threads.rs`),
// never in a unit test under the multi-threaded harness.

#[test]
fn only_one_idle_unload_timer_can_be_active() {
    let active = Arc::new(AtomicBool::new(false));
    let barrier = Arc::new(std::sync::Barrier::new(16));
    let workers: Vec<_> = (0..16)
        .map(|_| {
            let active = Arc::clone(&active);
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                claim_idle_timer(&active)
            })
        })
        .collect();
    let claims = workers
        .into_iter()
        .map(|worker| worker.join().unwrap())
        .filter(|claimed| *claimed)
        .count();

    assert_eq!(claims, 1);
    active.store(false, Ordering::Release);
    assert!(claim_idle_timer(&active));
}

#[test]
fn idle_deadline_recheck_keeps_a_recently_used_model_loaded() {
    let last_used = Instant::now();

    assert!(!idle_expired(
        last_used,
        last_used + TRANSCRIPTION_IDLE_TTL - Duration::from_millis(1),
        TRANSCRIPTION_IDLE_TTL,
    ));
    assert!(idle_expired(
        last_used,
        last_used + TRANSCRIPTION_IDLE_TTL,
        TRANSCRIPTION_IDLE_TTL,
    ));
}

#[tokio::test]
async fn blocking_inference_keeps_its_permit_if_its_async_caller_is_dropped() {
    let permits = Arc::new(tokio::sync::Semaphore::new(1));
    let permit = Arc::clone(&permits).acquire_owned().await.unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let child = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let _ = started_tx.send(());
        let _ = release_rx.recv();
    });

    started_rx.await.unwrap();
    child.abort();
    assert!(Arc::clone(&permits).try_acquire_owned().is_err());
    release_tx.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        loop {
            if let Ok(permit) = Arc::clone(&permits).try_acquire_owned() {
                drop(permit);
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn stale_idle_timer_rechecks_use_after_waiting_for_inference_gate() {
    let idle_ttl = Duration::from_millis(100);
    let permits = Arc::new(tokio::sync::Semaphore::new(1));
    let inference_permit = Arc::clone(&permits).acquire_owned().await.unwrap();
    let last_used = Arc::new(parking_lot::Mutex::new(
        Instant::now() - idle_ttl + Duration::from_millis(30),
    ));
    let resident_model = Arc::new(parking_lot::Mutex::new(Some(())));
    let cancel = tokio_util::sync::CancellationToken::new();
    let timer = tokio::spawn(wait_for_idle_permit(
        Arc::clone(&permits),
        Arc::clone(&last_used),
        cancel,
        idle_ttl,
    ));

    // The timer's first deadline passes while inference still owns the
    // gate. Inference uses the model again before releasing that gate.
    tokio::time::sleep(Duration::from_millis(50)).await;
    *last_used.lock() = Instant::now();
    drop(inference_permit);

    tokio::pin!(timer);
    assert!(tokio::time::timeout(Duration::from_millis(20), &mut timer)
        .await
        .is_err());
    assert!(resident_model.lock().is_some());
    let idle_permit = tokio::time::timeout(Duration::from_secs(1), &mut timer)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(resident_model.lock().take().is_some());
    drop(idle_permit);
}

#[test]
fn compression_ratio_flags_repetition_loops() {
    let healthy = "The quarterly numbers were up eleven percent across enterprise renewals.";
    let looping = "thank you thank you thank you thank you thank you thank you thank you";

    assert!(compression_ratio(healthy) < whisper::COMPRESSION_RATIO_THRESHOLD);
    assert!(compression_ratio(looping) > whisper::COMPRESSION_RATIO_THRESHOLD);
}

#[test]
fn argmax_picks_the_largest_value() {
    assert_eq!(argmax(&[0.1, 0.9, 0.4]).unwrap(), 1);
    assert!(argmax(&[]).is_err());
}

#[test]
fn whisper_window_samples_matches_30s_encoder_geometry() {
    assert_eq!(
        WHISPER_WINDOW_SAMPLES,
        whisper::N_FRAMES * whisper::HOP_LENGTH
    );
}

struct SyntheticWindowSource {
    remaining: usize,
    window_len: usize,
    pulled: usize,
}

impl PcmWindowSource for SyntheticWindowSource {
    fn next_window(&mut self) -> Result<Option<Vec<f32>>, AppError> {
        if self.remaining == 0 {
            return Ok(None);
        }
        self.remaining -= 1;
        self.pulled += 1;
        Ok(Some(vec![0.0; self.window_len]))
    }

    fn duration_ms(&self) -> u64 {
        (self.pulled as u64)
            .saturating_mul(self.window_len as u64)
            .saturating_mul(1_000)
            / u64::from(TARGET_SAMPLE_RATE)
    }
}

#[test]
fn streaming_window_loop_stops_promptly_when_cancelled_between_windows() {
    let cancel = CancellationToken::new();
    let mut source = SyntheticWindowSource {
        remaining: 10,
        window_len: 16_000, // 1 s synthetic windows
        pulled: 0,
    };
    let mut seen_windows = Vec::new();
    let cancel_check = cancel.clone();

    let err = run_window_loop(
        &mut source,
        &|| cancel_check.is_cancelled(),
        |samples, start_ms, end_ms| {
            seen_windows.push((samples.len(), start_ms, end_ms));
            if seen_windows.len() == 2 {
                cancel.cancel();
            }
            Ok(())
        },
    )
    .unwrap_err();

    assert!(
        matches!(err, AppError::Cancelled(_)),
        "expected AppError::Cancelled, got {err:?}"
    );
    assert_eq!(
        seen_windows,
        vec![(16_000, 0, 1_000), (16_000, 1_000, 2_000)]
    );
    // Window 3 must never be decoded/pulled once cancelled after window 2.
    assert_eq!(source.pulled, 2);
}

#[test]
fn streaming_window_loop_handles_recordings_longer_than_two_hours_without_cap_or_drift() {
    // 300 × 30 s = 2.5 hours, verifying there is no arbitrary 2-hour cap and
    // that window timestamps advance monotonically without overflow/drift.
    let mut source = SyntheticWindowSource {
        remaining: 300,
        window_len: WHISPER_WINDOW_SAMPLES,
        pulled: 0,
    };
    let mut count = 0u64;
    let mut last_end_ms = 0u64;

    run_window_loop(&mut source, &|| false, |samples, start_ms, end_ms| {
        assert_eq!(samples.len(), WHISPER_WINDOW_SAMPLES);
        assert_eq!(start_ms, count * 30_000);
        assert_eq!(end_ms, (count + 1) * 30_000);
        last_end_ms = end_ms;
        count += 1;
        Ok(())
    })
    .unwrap();

    assert_eq!(count, 300);
    assert_eq!(last_end_ms, 9_000_000);
    assert_eq!(source.duration_ms(), 9_000_000);
}

struct EmptyModelRepo;

#[async_trait]
impl DownloadedModelRepository for EmptyModelRepo {
    async fn delete(&self, _model_id: &str) -> AppResult<()> {
        unreachable!()
    }
    async fn find_by_model_id(&self, _model_id: &str) -> AppResult<Option<DownloadedModel>> {
        Ok(None)
    }
    async fn list(&self) -> AppResult<Vec<DownloadedModel>> {
        Ok(Vec::new())
    }
    async fn delete_by_model_id_if_not_active(
        &self,
        _model_id: &str,
        _active_model_id: &str,
    ) -> AppResult<bool> {
        unreachable!()
    }
    async fn find_by_id(&self, _id: &str) -> AppResult<Option<DownloadedModel>> {
        Ok(None)
    }
    async fn save(&self, _model: &DownloadedModel) -> AppResult<()> {
        unreachable!()
    }
    async fn is_downloaded(&self, _model_id: &str) -> AppResult<bool> {
        Ok(false)
    }
    async fn has_any_embedding_model(&self) -> AppResult<bool> {
        Ok(false)
    }
    async fn delete_if_not_active(&self, _id: &str) -> AppResult<Option<DownloadedModel>> {
        unreachable!()
    }
}

#[tokio::test]
async fn transcribe_cancellable_returns_cancelled_immediately_when_token_is_cancelled() {
    let service = WhisperTranscriptionService::new(
        Arc::new(EmptyModelRepo),
        Arc::new(BackgroundTasks::default()),
    );
    let cancel = CancellationToken::new();
    cancel.cancel();

    let err = service
        .transcribe_cancellable(Path::new("/nonexistent/audio.wav"), cancel)
        .await
        .unwrap_err();

    assert!(
        matches!(err, AppError::Cancelled(_)),
        "expected AppError::Cancelled, got {err:?}"
    );
}

#[tokio::test]
async fn cancel_scope_triggers_when_async_future_is_dropped() {
    let caller = CancellationToken::new();
    let background = CancellationToken::new();
    let (scope, guard) = CancelScope::new(caller, background);

    assert!(!scope.is_cancelled());
    drop(guard);
    assert!(scope.is_cancelled());
}
