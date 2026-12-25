//! Transcription engine: audio decoding, whisper inference, transcript rendering.

pub mod audio_decode;
pub mod whisper;

pub use audio_decode::{decode_to_mono_16k, DecodedAudio, Mono16kStream, WHISPER_WINDOW_SAMPLES};
pub use whisper::{limit_candle_threads, prefer_float_weights, WhisperTranscriptionService};
