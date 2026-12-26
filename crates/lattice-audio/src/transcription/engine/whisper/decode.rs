//! The decode loop: mel windows, language detection, temperature fallback,
//! and timestamped segments for already-decoded PCM.

use candle_core::{IndexOp, Tensor, D};
use candle_transformers::models::whisper::{self as whisper};

use super::{DecodeResult, LoadedWhisper};
use crate::transcription::engine::audio_decode::{TARGET_SAMPLE_RATE, WHISPER_WINDOW_SAMPLES};
use lattice_core::application::ports::transcription_port::TranscriptSegment;
use lattice_core::shared::error::AppError;
use lattice_core::shared::runtime::with_autorelease_pool;

/// Incremental source of mono 16 kHz PCM windows, each bounded to at most one
/// 30-second Whisper encoder window ([`WHISPER_WINDOW_SAMPLES`]).
pub(super) trait PcmWindowSource {
    /// Returns the next window of mono 16 kHz samples, or `Ok(None)` at EOF.
    fn next_window(&mut self) -> Result<Option<Vec<f32>>, AppError>;

    /// Total duration of audio represented by this source, in milliseconds.
    fn duration_ms(&self) -> u64;
}

/// Streams an owned in-memory PCM buffer in bounded 30-second Whisper windows.
pub(super) struct SliceWindowSource {
    samples: Vec<f32>,
    offset: usize,
}

impl SliceWindowSource {
    pub(super) fn new(samples: Vec<f32>) -> Self {
        Self { samples, offset: 0 }
    }
}

impl PcmWindowSource for SliceWindowSource {
    fn next_window(&mut self) -> Result<Option<Vec<f32>>, AppError> {
        if self.offset >= self.samples.len() {
            return Ok(None);
        }
        let end = self
            .offset
            .saturating_add(WHISPER_WINDOW_SAMPLES)
            .min(self.samples.len());
        let window = self
            .samples
            .get(self.offset..end)
            .ok_or_else(|| AppError::InvalidData("audio window out of range".into()))?
            .to_vec();
        self.offset = end;
        Ok(Some(window))
    }

    fn duration_ms(&self) -> u64 {
        (self.samples.len() as u64).saturating_mul(1_000) / u64::from(TARGET_SAMPLE_RATE)
    }
}

#[cfg(any(test, feature = "test-support"))]
struct BorrowedSliceWindowSource<'a> {
    samples: &'a [f32],
    offset: usize,
}

#[cfg(any(test, feature = "test-support"))]
impl PcmWindowSource for BorrowedSliceWindowSource<'_> {
    fn next_window(&mut self) -> Result<Option<Vec<f32>>, AppError> {
        if self.offset >= self.samples.len() {
            return Ok(None);
        }
        let end = self
            .offset
            .saturating_add(WHISPER_WINDOW_SAMPLES)
            .min(self.samples.len());
        let window = self
            .samples
            .get(self.offset..end)
            .ok_or_else(|| AppError::InvalidData("audio window out of range".into()))?
            .to_vec();
        self.offset = end;
        Ok(Some(window))
    }

    fn duration_ms(&self) -> u64 {
        (self.samples.len() as u64).saturating_mul(1_000) / u64::from(TARGET_SAMPLE_RATE)
    }
}

fn cancelled_error() -> AppError {
    AppError::Cancelled("Transcription cancelled".to_string())
}

fn inference_error(e: candle_core::Error) -> AppError {
    AppError::Other(format!("whisper inference failed: {e}"))
}

pub(super) fn argmax(values: &[f32]) -> Result<u32, AppError> {
    values
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(index, _)| index as u32)
        .ok_or_else(|| AppError::InvalidData("empty logits".into()))
}

/// Cheap stand-in for gzip compression ratio: total bytes over distinct 8-byte
/// shingles. Repetition loops — whisper's classic failure mode — collapse the
/// shingle set and push the ratio well past the threshold.
pub(super) fn compression_ratio(text: &str) -> f64 {
    let bytes = text.as_bytes();
    if bytes.len() < 8 {
        return 1.0;
    }
    let distinct: std::collections::HashSet<&[u8]> = bytes.windows(8).collect();
    bytes.len() as f64 / distinct.len().max(1) as f64
}

/// Compute the mel spectrogram for one bounded window of mono 16 kHz PCM as a
/// `(1, n_mel, N_FRAMES)` tensor.
fn mel_window_samples(loaded: &LoadedWhisper, samples: &[f32]) -> Result<Tensor, AppError> {
    let mel = whisper::audio::pcm_to_mel(&loaded.config, samples, &loaded.mel_filters);
    let n_mel = loaded.config.num_mel_bins;
    let frames = mel.len() / n_mel.max(1);

    // Whisper is trained on exactly 30 s (`N_FRAMES`) of mel and expects that
    // shape even when the audio is shorter — OpenAI's reference implementation
    // calls this `pad_or_trim`. `pcm_to_mel` already zero-pads past `N_FRAMES`,
    // so the full window is always available; narrowing to the *content* length
    // instead would hand the encoder a 7 s spectrogram for a 7 s file and make
    // it hallucinate trailing text with timestamps past the end of the audio.
    if frames < whisper::N_FRAMES {
        return Err(AppError::InvalidData(
            "mel spectrogram is shorter than a 30 s window".into(),
        ));
    }

    Tensor::from_vec(mel, (1, n_mel, frames), &loaded.device)
        .and_then(|tensor| tensor.narrow(2, 0, whisper::N_FRAMES))
        .map_err(inference_error)
}

/// The encoder's view of one mel window. It is the slowest step on a CPU and
/// its result holds for every decoder pass over that window.
fn encode_window(loaded: &mut LoadedWhisper, mel: &Tensor) -> Result<Tensor, AppError> {
    #[cfg(test)]
    {
        loaded.encoder_passes += 1;
    }
    loaded
        .model
        .encoder
        .forward(mel, true)
        .map_err(inference_error)
}

/// Detect the spoken language from the first window.
fn detect_language(loaded: &mut LoadedWhisper, audio: &Tensor) -> Result<(u32, String), AppError> {
    let language_ids: Vec<u32> = loaded.language_tokens.iter().map(|(id, _)| *id).collect();
    let ids_tensor =
        Tensor::new(language_ids.as_slice(), &loaded.device).map_err(inference_error)?;

    loaded.model.reset_kv_cache();
    let tokens = Tensor::new(&[[loaded.sot]], &loaded.device).map_err(inference_error)?;
    let ys = loaded
        .model
        .decoder
        .forward(&tokens, audio, true)
        .map_err(inference_error)?;

    let logits = loaded
        .model
        .decoder
        .final_linear(&ys.i(..1).map_err(inference_error)?)
        .and_then(|logits| logits.i(0)?.i(0))
        .and_then(|logits| logits.index_select(&ids_tensor, 0))
        .map_err(inference_error)?;
    let probs = candle_nn::ops::softmax(&logits, D::Minus1)
        .and_then(|probs| probs.to_vec1::<f32>())
        .map_err(inference_error)?;

    let best = argmax(&probs)? as usize;
    let (id, tag) = loaded
        .language_tokens
        .get(best)
        .ok_or_else(|| AppError::InvalidData("language probabilities out of range".into()))?;
    Ok((*id, tag.clone()))
}

/// Decode one encoded window at one temperature, stopping cooperatively if
/// `is_cancelled` triggers between autoregressive token steps.
fn decode_window(
    loaded: &mut LoadedWhisper,
    audio: &Tensor,
    temperature: f64,
    language_token: Option<u32>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<DecodeResult, AppError> {
    loaded.model.reset_kv_cache();

    let mut tokens = vec![loaded.sot];
    if let Some(language) = language_token {
        tokens.push(language);
    }
    tokens.push(loaded.transcribe);

    let mut sum_logprob = 0f64;
    let mut no_speech_prob = f64::NAN;
    let mut rng = rand::thread_rng();

    let max_steps = loaded.config.max_target_positions / 2;
    for step in 0..max_steps {
        if is_cancelled() {
            return Err(cancelled_error());
        }
        let input = Tensor::new(tokens.as_slice(), &loaded.device)
            .and_then(|tensor| tensor.unsqueeze(0))
            .map_err(inference_error)?;

        let ys = loaded
            .model
            .decoder
            .forward(&input, audio, step == 0)
            .map_err(inference_error)?;

        if step == 0 {
            let logits = loaded
                .model
                .decoder
                .final_linear(&ys.i(..1).map_err(inference_error)?)
                .and_then(|logits| logits.i(0)?.i(0))
                .map_err(inference_error)?;
            no_speech_prob = candle_nn::ops::softmax(&logits, 0)
                .and_then(|probs| probs.i(loaded.no_speech as usize)?.to_scalar::<f32>())
                .map_err(inference_error)? as f64;
        }

        let (_, seq_len, _) = ys.dims3().map_err(inference_error)?;
        let logits = loaded
            .model
            .decoder
            .final_linear(&ys.i((..1, seq_len - 1..)).map_err(inference_error)?)
            .and_then(|logits| logits.i(0)?.i(0))
            .and_then(|logits| logits.broadcast_add(&loaded.suppress))
            .map_err(inference_error)?;

        let next = if temperature > 0.0 {
            let probs = candle_nn::ops::softmax(
                &(&logits / temperature).map_err(inference_error)?,
                D::Minus1,
            )
            .and_then(|probs| probs.to_vec1::<f32>())
            .map_err(inference_error)?;

            match rand::distributions::WeightedIndex::new(&probs) {
                Ok(distribution) => {
                    use rand::distributions::Distribution;
                    distribution.sample(&mut rng) as u32
                }
                // All-zero or non-finite weights: fall back to greedy.
                Err(_) => argmax(&probs)?,
            }
        } else {
            let values = logits.to_vec1::<f32>().map_err(inference_error)?;
            argmax(&values)?
        };

        let probs = candle_nn::ops::softmax(&logits, D::Minus1)
            .and_then(|probs| probs.i(next as usize)?.to_scalar::<f32>())
            .map_err(inference_error)?;
        sum_logprob += (probs as f64).ln();

        tokens.push(next);

        if next == loaded.eot || tokens.len() > loaded.config.max_target_positions {
            break;
        }
    }

    let text = loaded
        .tokenizer
        .decode(&tokens, true)
        .map_err(|e| AppError::TokenizationError {
            reason: format!("could not decode whisper tokens: {e}"),
        })?;

    let avg_logprob = sum_logprob / tokens.len().max(1) as f64;

    Ok(DecodeResult {
        compression_ratio: compression_ratio(&text),
        tokens,
        avg_logprob,
        no_speech_prob,
    })
}

/// Walk the temperature schedule, accepting the first plausible decode.
///
/// This is what rescues whisper's repetition-loop failure mode.
fn decode_with_fallback(
    loaded: &mut LoadedWhisper,
    audio: &Tensor,
    language_token: Option<u32>,
    is_cancelled: &dyn Fn() -> bool,
) -> Result<DecodeResult, AppError> {
    let mut last: Option<DecodeResult> = None;

    for (index, temperature) in whisper::TEMPERATURES.iter().enumerate() {
        if is_cancelled() {
            return Err(cancelled_error());
        }
        let result = decode_window(loaded, audio, *temperature, language_token, is_cancelled)?;

        let plausible = result.avg_logprob >= whisper::LOGPROB_THRESHOLD
            && result.compression_ratio <= whisper::COMPRESSION_RATIO_THRESHOLD;
        if plausible || index == whisper::TEMPERATURES.len() - 1 {
            return Ok(result);
        }
        last = Some(result);
    }

    last.ok_or_else(|| AppError::InvalidData("whisper produced no decode".into()))
}

/// Split a decoded window into segments on its timestamp tokens.
fn segments_from_tokens(
    loaded: &LoadedWhisper,
    result: &DecodeResult,
    time_offset_ms: u64,
    window_end_ms: u64,
) -> Result<Vec<TranscriptSegment>, AppError> {
    let mut segments = Vec::new();
    let mut pending: Vec<u32> = Vec::new();
    let mut segment_start_ms: Option<u64> = None;

    let mut push = |start_ms: u64, end_ms: u64, tokens: &[u32]| -> Result<(), AppError> {
        if tokens.is_empty() {
            return Ok(());
        }
        // A short final window is padded out to 30 s, so whisper can emit
        // timestamps past the end of the recording. Clamp to the real content
        // end and drop anything that starts after the audio does.
        if start_ms >= window_end_ms {
            return Ok(());
        }
        let end_ms = end_ms.min(window_end_ms);
        let text =
            loaded
                .tokenizer
                .decode(tokens, true)
                .map_err(|e| AppError::TokenizationError {
                    reason: format!("could not decode whisper tokens: {e}"),
                })?;
        let text = text.trim();
        if !text.is_empty() {
            segments.push(TranscriptSegment {
                start_ms,
                end_ms: end_ms.max(start_ms),
                text: text.to_string(),
            });
        }
        Ok(())
    };

    for token in &result.tokens {
        let token = *token;
        if token == loaded.sot || token == loaded.eot {
            continue;
        }
        if token > loaded.no_timestamps {
            // Timestamp tokens count in 20 ms steps from the window start.
            let relative_ms = u64::from(token - loaded.no_timestamps - 1).saturating_mul(1000) / 50;
            let absolute_ms = time_offset_ms.saturating_add(relative_ms);

            match segment_start_ms {
                None => segment_start_ms = Some(absolute_ms),
                Some(start_ms) => {
                    push(start_ms, absolute_ms, &pending)?;
                    pending.clear();
                    segment_start_ms = Some(absolute_ms);
                }
            }
            continue;
        }
        pending.push(token);
    }

    // Flush trailing text that never got a closing timestamp.
    if !pending.is_empty() {
        let start_ms = segment_start_ms.unwrap_or(time_offset_ms);
        push(start_ms, window_end_ms, &pending)?;
    }

    Ok(segments)
}

/// Streams bounded 30-second PCM windows from `source`, checking `is_cancelled`
/// before and after every window decode so long recordings stop promptly on
/// cancellation while holding only one window in memory at a time.
pub(super) fn run_window_loop<S, F>(
    source: &mut S,
    is_cancelled: &dyn Fn() -> bool,
    mut on_window: F,
) -> Result<(), AppError>
where
    S: PcmWindowSource + ?Sized,
    F: FnMut(&[f32], u64, u64) -> Result<(), AppError>,
{
    let mut processed_samples: u64 = 0;

    loop {
        if is_cancelled() {
            return Err(cancelled_error());
        }
        let Some(window) = source.next_window()? else {
            break;
        };
        if is_cancelled() {
            return Err(cancelled_error());
        }

        let segment_frames = (window.len() / whisper::HOP_LENGTH).min(whisper::N_FRAMES);
        let window_samples = segment_frames * whisper::HOP_LENGTH;
        if segment_frames > 0 {
            let time_offset_ms =
                processed_samples.saturating_mul(1_000) / u64::from(TARGET_SAMPLE_RATE);
            let window_end_ms = processed_samples
                .saturating_add(window_samples as u64)
                .saturating_mul(1_000)
                / u64::from(TARGET_SAMPLE_RATE);
            let slice = window
                .get(..window_samples)
                .ok_or_else(|| AppError::InvalidData("audio window out of range".into()))?;
            on_window(slice, time_offset_ms, window_end_ms)?;
        }

        processed_samples = processed_samples.saturating_add(window.len() as u64);
    }

    Ok(())
}

/// Transcribe an incremental stream of bounded 30-second PCM windows.
///
/// Window decoding via `source.next_window()` stays on the caller's blocking
/// thread (so non-`Send` container/codec readers never cross threads), while
/// `pool`, when provided, runs each window's Whisper encoder/decoder pass on
/// the bounded Rayon inference pool inside its own autorelease pool.
pub(super) fn transcribe_stream<S: PcmWindowSource + ?Sized>(
    loaded: &mut LoadedWhisper,
    source: &mut S,
    pool: Option<&rayon::ThreadPool>,
    is_cancelled: &(dyn Fn() -> bool + Sync),
) -> Result<(Vec<TranscriptSegment>, String), AppError> {
    let mut segments: Vec<TranscriptSegment> = Vec::new();
    // Language: detected once from the first window, then pinned for the file.
    let mut language: Option<(Option<u32>, String)> = None;

    run_window_loop(
        source,
        is_cancelled,
        |samples, time_offset_ms, window_end_ms| {
            let run_window = || -> Result<Vec<TranscriptSegment>, AppError> {
                let mel = mel_window_samples(loaded, samples)?;
                let audio = encode_window(loaded, &mel)?;
                if is_cancelled() {
                    return Err(cancelled_error());
                }
                let language_token = match &language {
                    Some((token, _)) => *token,
                    None => {
                        let (token, tag) = if loaded.language_tokens.is_empty() {
                            (None, "en".to_string())
                        } else {
                            let (token, tag) = detect_language(loaded, &audio)?;
                            (Some(token), tag)
                        };
                        language = Some((token, tag));
                        token
                    }
                };
                let result = decode_with_fallback(loaded, &audio, language_token, is_cancelled)?;

                let is_silence = result.no_speech_prob > whisper::NO_SPEECH_THRESHOLD
                    && result.avg_logprob < whisper::LOGPROB_THRESHOLD;

                if is_silence {
                    Ok(Vec::new())
                } else {
                    segments_from_tokens(loaded, &result, time_offset_ms, window_end_ms)
                }
            };

            let window_segments = match pool {
                Some(threads) => threads.install(|| with_autorelease_pool(run_window))?,
                None => with_autorelease_pool(run_window)?,
            };
            segments.extend(window_segments);
            Ok(())
        },
    )?;

    Ok((
        segments,
        language.map_or_else(|| "en".to_string(), |(_, tag)| tag),
    ))
}

/// Transcribe already-decoded PCM in memory (used by tests and e2e helpers).
#[cfg(any(test, feature = "test-support"))]
pub(super) fn transcribe_pcm(
    loaded: &mut LoadedWhisper,
    pcm: &[f32],
) -> Result<(Vec<TranscriptSegment>, String), AppError> {
    let mut source = BorrowedSliceWindowSource {
        samples: pcm,
        offset: 0,
    };
    transcribe_stream(loaded, &mut source, None, &|| false)
}
