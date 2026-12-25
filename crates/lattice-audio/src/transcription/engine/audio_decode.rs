//! Audio decoding for the transcription engine.
//!
//! Streams any container symphonia understands into bounded mono 16 kHz f32
//! windows (matching whisper's 30-second encoder window) so peak decoded PCM
//! RAM stays O(1) (~1.92 MiB per window) regardless of recording duration.
//! Decode ▸ downmix ▸ resample happen together in one pass.

use lattice_core::shared::error::AppError;
use rubato::{FftFixedIn, Resampler};
use std::collections::VecDeque;
use std::path::Path;
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use tracing::debug;

/// Sample rate whisper's mel front-end expects.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// Number of mono 16 kHz samples in one 30-second Whisper encoder window
/// (`30 s * 16_000 Hz = 480_000` samples ≈ 1.92 MiB of `f32`).
///
/// Bound dictated by Whisper's fixed 30-second mel input architecture
/// (`N_FRAMES * HOP_LENGTH = 3000 * 160`), keeping decoded PCM memory O(1)
/// regardless of total recording length.
pub const WHISPER_WINDOW_SAMPLES: usize = 30 * TARGET_SAMPLE_RATE as usize;

/// Frames handed to the resampler per call. Small enough to keep the staging
/// buffer tiny, large enough that the FFT is not call-dominated.
const RESAMPLER_CHUNK: usize = 1024;

fn resample_error(e: impl std::fmt::Display) -> AppError {
    AppError::InvalidData(format!("audio resampling failed: {e}"))
}

/// Fully decoded audio, ready for the mel front-end.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    /// Mono f32 at exactly 16 000 Hz, in [-1.0, 1.0].
    pub samples: Vec<f32>,
    /// Duration of `samples`.
    pub duration_ms: u64,
    /// Sample rate of the source file, before resampling.
    pub source_sample_rate: u32,
    /// Channel count of the source file, before downmixing.
    pub channels: u16,
}

/// Streaming mono 16 kHz f32 audio decoder backed by symphonia + rubato.
///
/// Decodes, downmixes, and resamples incrementally on demand, holding only one
/// bounded window plus packet/resampler staging buffers in memory at a time.
pub struct Mono16kStream {
    display: String,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    source_sample_rate: u32,
    channels: u16,
    resampler: Option<FftFixedIn<f32>>,
    staging: Vec<f32>,
    pending: VecDeque<f32>,
    interleaved: Option<SampleBuffer<f32>>,
    decoded_any: bool,
    eof: bool,
    total_samples: u64,
}

impl Mono16kStream {
    /// Opens an audio container at `path` for incremental mono 16 kHz decoding.
    ///
    /// Reads only container/codec headers; audio packets are decoded lazily as
    /// [`Self::next_window`] is called.
    pub fn open(path: &Path) -> Result<Self, AppError> {
        let display = path.display().to_string();
        let file = std::fs::File::open(path).map_err(|e| AppError::ContentExtraction {
            path: display.clone(),
            reason: format!("Could not open the audio file: {e}"),
        })?;

        let stream = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|value| value.to_str()) {
            hint.with_extension(ext);
        }

        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };

        let probed = symphonia::default::get_probe()
            .format(&hint, stream, &format_opts, &MetadataOptions::default())
            .map_err(|e| AppError::ContentExtraction {
                path: display.clone(),
                reason: format!("Lattice could not read this audio file: {e}"),
            })?;

        let format = probed.format;

        let track = format
            .tracks()
            .iter()
            .find(|track| track.codec_params.codec != CODEC_TYPE_NULL)
            .ok_or_else(|| AppError::ContentExtraction {
                path: display.clone(),
                reason: "This file has no decodable audio track.".to_string(),
            })?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();

        let source_sample_rate = codec_params.sample_rate.ok_or_else(|| {
            AppError::InvalidData(format!("audio track has no sample rate ({display})"))
        })?;
        let channels = codec_params
            .channels
            .map(|value| value.count())
            .unwrap_or(1)
            .max(1);

        let decoder = symphonia::default::get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| AppError::ContentExtraction {
                path: display.clone(),
                reason: match path
                    .extension()
                    .and_then(|value| value.to_str())
                    .map(str::to_ascii_lowercase)
                    .as_deref()
                {
                    Some("wma") => "Lattice cannot decode .wma audio yet.".to_string(),
                    _ => format!("Lattice cannot decode this audio codec yet: {e}"),
                },
            })?;

        let resampler = if source_sample_rate == TARGET_SAMPLE_RATE {
            None
        } else {
            Some(
                FftFixedIn::<f32>::new(
                    source_sample_rate as usize,
                    TARGET_SAMPLE_RATE as usize,
                    RESAMPLER_CHUNK,
                    2,
                    1,
                )
                .map_err(|e| {
                    AppError::InvalidData(format!("could not build the audio resampler: {e}"))
                })?,
            )
        };

        Ok(Self {
            display,
            format,
            decoder,
            track_id,
            source_sample_rate,
            channels: u16::try_from(channels).unwrap_or(u16::MAX),
            resampler,
            staging: Vec::new(),
            pending: VecDeque::new(),
            interleaved: None,
            decoded_any: false,
            eof: false,
            total_samples: 0,
        })
    }

    /// Sample rate of the source file, before resampling.
    pub fn source_sample_rate(&self) -> u32 {
        self.source_sample_rate
    }

    /// Channel count of the source file, before downmixing.
    pub fn channels(&self) -> u16 {
        self.channels
    }

    /// Total mono 16 kHz samples yielded so far.
    pub fn total_samples(&self) -> u64 {
        self.total_samples
    }

    /// Total duration of audio yielded so far, in milliseconds.
    pub fn total_duration_ms(&self) -> u64 {
        self.total_samples.saturating_mul(1_000) / u64::from(TARGET_SAMPLE_RATE)
    }

    fn flush_resampler(&mut self) -> Result<(), AppError> {
        match self.resampler.as_mut() {
            None => {
                self.pending.extend(self.staging.drain(..));
            }
            Some(resampler) => {
                if !self.staging.is_empty() {
                    let tail: Vec<f32> = std::mem::take(&mut self.staging);
                    let resampled = resampler
                        .process_partial(Some(&[tail]), None)
                        .map_err(resample_error)?;
                    if let Some(channel) = resampled.into_iter().next() {
                        self.pending.extend(channel);
                    }
                }
                let flushed = resampler
                    .process_partial::<Vec<f32>>(None, None)
                    .map_err(resample_error)?;
                if let Some(channel) = flushed.into_iter().next() {
                    self.pending.extend(channel);
                }
            }
        }
        Ok(())
    }

    /// Decodes and returns the next window of at most `max_samples` mono 16 kHz
    /// samples, or `Ok(None)` once the audio stream has reached EOF.
    pub fn next_window(&mut self, max_samples: usize) -> Result<Option<Vec<f32>>, AppError> {
        let target = max_samples.max(1);

        while self.pending.len() < target && !self.eof {
            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.eof = true;
                    if self.decoded_any {
                        self.flush_resampler()?;
                    }
                    break;
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.eof = true;
                    if self.decoded_any {
                        self.flush_resampler()?;
                    }
                    break;
                }
                Err(err) => {
                    return Err(AppError::ContentExtraction {
                        path: self.display.clone(),
                        reason: format!("Lattice could not read this audio file: {err}"),
                    })
                }
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            let audio_buf = match self.decoder.decode(&packet) {
                Ok(buf) => buf,
                // Recoverable: a corrupt frame in the middle of an otherwise fine file.
                Err(SymphoniaError::DecodeError(reason)) => {
                    debug!(reason, "skipping malformed audio packet");
                    continue;
                }
                Err(SymphoniaError::IoError(err))
                    if err.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.eof = true;
                    if self.decoded_any {
                        self.flush_resampler()?;
                    }
                    break;
                }
                Err(err) => {
                    return Err(AppError::ContentExtraction {
                        path: self.display.clone(),
                        reason: format!("Lattice could not decode this audio file: {err}"),
                    })
                }
            };

            self.decoded_any = true;

            let spec = *audio_buf.spec();
            let capacity = audio_buf.capacity() as u64;
            let buffer = self
                .interleaved
                .get_or_insert_with(|| SampleBuffer::<f32>::new(capacity, spec));
            if buffer.capacity() < audio_buf.frames() * spec.channels.count() {
                *buffer = SampleBuffer::<f32>::new(capacity, spec);
            }
            buffer.copy_interleaved_ref(audio_buf);

            // Downmix interleaved frames to mono by averaging channels.
            let frame_channels = spec.channels.count().max(1);
            let inv = 1.0 / frame_channels as f32;
            for frame in buffer.samples().chunks_exact(frame_channels) {
                self.staging.push(frame.iter().sum::<f32>() * inv);
            }

            match self.resampler.as_mut() {
                None => {
                    self.pending.extend(self.staging.drain(..));
                }
                Some(resampler) => {
                    let needed = resampler.input_frames_next();
                    while self.staging.len() >= needed {
                        let chunk: Vec<f32> = self.staging.drain(..needed).collect();
                        let resampled =
                            resampler.process(&[chunk], None).map_err(resample_error)?;
                        if let Some(channel) = resampled.into_iter().next() {
                            self.pending.extend(channel);
                        }
                    }
                }
            }
        }

        if self.eof && !self.decoded_any {
            return Err(AppError::ContentExtraction {
                path: self.display.clone(),
                reason: "This file contains no decodable audio.".to_string(),
            });
        }

        if self.pending.is_empty() {
            return Ok(None);
        }

        let take = self.pending.len().min(target);
        let window: Vec<f32> = self.pending.drain(..take).collect();
        self.total_samples = self.total_samples.saturating_add(window.len() as u64);
        Ok(Some(window))
    }
}

/// Decode any container symphonia supports to mono 16 kHz f32 by draining
/// [`Mono16kStream`]. Prefer [`Mono16kStream`] directly for long recordings so
/// PCM memory remains bounded to a single 30-second window.
pub fn decode_to_mono_16k(path: &Path) -> Result<DecodedAudio, AppError> {
    let mut stream = Mono16kStream::open(path)?;
    let mut out = Vec::new();
    while let Some(window) = stream.next_window(WHISPER_WINDOW_SAMPLES)? {
        out.extend(window);
    }

    Ok(DecodedAudio {
        samples: out,
        duration_ms: stream.total_duration_ms(),
        source_sample_rate: stream.source_sample_rate(),
        channels: stream.channels(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::PI;

    fn write_sine(path: &Path, channels: u16, sample_rate: u32, seconds: f32) {
        let spec = hound::WavSpec {
            channels,
            sample_rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(path, spec).unwrap();
        let frames = (sample_rate as f32 * seconds) as usize;
        for frame in 0..frames {
            let value = (2.0 * PI * 440.0 * frame as f32 / sample_rate as f32).sin();
            let sample = (value * i16::MAX as f32 * 0.5) as i16;
            for _ in 0..channels {
                writer.write_sample(sample).unwrap();
            }
        }
        writer.finalize().unwrap();
    }

    fn fixture(name: &str, channels: u16, sample_rate: u32, seconds: f32) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        write_sine(&dir.path().join(name), channels, sample_rate, seconds);
        dir
    }

    #[test]
    fn decodes_generated_wav_to_16k_mono() {
        let dir = fixture("tone.wav", 2, 44_100, 3.0);
        let decoded = decode_to_mono_16k(&dir.path().join("tone.wav")).unwrap();

        assert_eq!(decoded.channels, 2);
        assert_eq!(decoded.source_sample_rate, 44_100);
        assert!(
            (decoded.samples.len() as i64 - 48_000).abs() < 1_600,
            "expected ~48000 samples, got {}",
            decoded.samples.len()
        );
        assert!(
            (decoded.duration_ms as i64 - 3000).abs() < 100,
            "expected ~3000 ms, got {}",
            decoded.duration_ms
        );
    }

    #[test]
    fn passes_through_16k_mono_unresampled() {
        let dir = fixture("tone.wav", 1, 16_000, 1.0);
        let decoded = decode_to_mono_16k(&dir.path().join("tone.wav")).unwrap();

        assert_eq!(decoded.source_sample_rate, 16_000);
        assert_eq!(decoded.channels, 1);
        assert!(
            (decoded.samples.len() as i64 - 16_000).abs() <= 16,
            "expected ~16000 samples, got {}",
            decoded.samples.len()
        );
    }

    #[test]
    fn streams_audio_in_bounded_windows_matching_full_decode() {
        let dir = fixture("tone.wav", 2, 44_100, 3.5);
        let path = dir.path().join("tone.wav");

        let full = decode_to_mono_16k(&path).unwrap();

        let window_cap = 16_000; // 1 s windows
        let mut stream = Mono16kStream::open(&path).unwrap();
        let mut windows = Vec::new();
        while let Some(window) = stream.next_window(window_cap).unwrap() {
            assert!(
                !window.is_empty() && window.len() <= window_cap,
                "window length {} exceeded bound {window_cap}",
                window.len()
            );
            windows.push(window);
        }

        assert!(
            windows.len() >= 3,
            "expected at least 3 windows, got {}",
            windows.len()
        );
        let concatenated: Vec<f32> = windows.into_iter().flatten().collect();
        assert_eq!(concatenated, full.samples);
        assert_eq!(stream.total_duration_ms(), full.duration_ms);
        assert!(stream.next_window(window_cap).unwrap().is_none());
    }

    #[test]
    fn streams_16k_mono_passthrough_in_bounded_windows() {
        let dir = fixture("tone.wav", 1, 16_000, 2.5);
        let path = dir.path().join("tone.wav");

        let window_cap = 16_000;
        let mut stream = Mono16kStream::open(&path).unwrap();
        let mut sizes = Vec::new();
        while let Some(window) = stream.next_window(window_cap).unwrap() {
            assert!(window.len() <= window_cap);
            sizes.push(window.len());
        }

        assert_eq!(sizes, vec![16_000, 16_000, 8_000]);
        assert_eq!(stream.total_samples(), 40_000);
        assert_eq!(stream.total_duration_ms(), 2_500);
    }

    #[test]
    fn rejects_a_non_audio_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not-really.mp3");
        std::fs::write(&path, b"this is plain text, not audio at all\n").unwrap();
        assert!(decode_to_mono_16k(&path).is_err());
        assert!(Mono16kStream::open(&path).is_err());
    }
}
