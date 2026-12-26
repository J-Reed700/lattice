//! Port for on-device speech-to-text.
//!
//! Audio ingest routes through this port: the extraction adapter asks it for a
//! transcript, the transcript becomes the document's text, and the timestamp
//! windows rendered from its segments become each chunk's `section`.
//!
//! A chat's voice conversation comes through it too, with audio already in
//! memory rather than in a file.
//!
//! Implementations must be `Send + Sync`, must not load a model until the first
//! `transcribe` call (nothing may block app startup), and must run inference off
//! the async runtime.

use crate::shared::error::AppError;
use async_trait::async_trait;
use std::path::Path;
use tokio_util::sync::CancellationToken;

/// One contiguous run of transcribed speech.
#[derive(Debug, Clone, PartialEq)]
pub struct TranscriptSegment {
    /// Offset of the first word from the start of the recording.
    pub start_ms: u64,
    /// Offset of the last word from the start of the recording.
    pub end_ms: u64,
    /// The spoken text, trimmed.
    pub text: String,
}

/// The full transcript of one audio file.
#[derive(Debug, Clone, PartialEq)]
pub struct Transcript {
    /// Segments in playback order.
    pub segments: Vec<TranscriptSegment>,
    /// BCP-47-ish language tag as reported by the model ("en", "de", …).
    pub language: String,
    /// Decoded audio duration.
    pub duration_ms: u64,
}

/// The transcription model that would be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveTranscriptionModel {
    /// Catalog id, to remove or download the model with.
    pub model_id: String,
    /// Display name.
    pub name: String,
}

/// Port for transcribing audio on-device.
#[async_trait]
pub trait TranscriptionPort: Send + Sync {
    /// Transcribe `audio` by streaming bounded PCM windows.
    ///
    /// Errors with [`AppError::ServiceNotAvailable`] when no transcription model
    /// is downloaded.
    async fn transcribe(&self, audio: &Path) -> Result<Transcript, AppError>;

    /// Transcribe `audio` cooperatively respecting `cancel` between windows.
    ///
    /// Errors with [`AppError::Cancelled`] when `cancel` is triggered before
    /// completion. Implementations that perform multi-window inference should
    /// override this to check `cancel` between windows on the blocking worker.
    async fn transcribe_cancellable(
        &self,
        audio: &Path,
        cancel: CancellationToken,
    ) -> Result<Transcript, AppError> {
        if cancel.is_cancelled() {
            return Err(AppError::Cancelled("Transcription cancelled".to_string()));
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(AppError::Cancelled("Transcription cancelled".to_string())),
            result = self.transcribe(audio) => result,
        }
    }

    /// Transcribe mono 16 kHz samples in [-1.0, 1.0].
    ///
    /// Errors with [`AppError::ServiceNotAvailable`] when no transcription model
    /// is downloaded.
    async fn transcribe_samples(&self, samples: Vec<f32>) -> Result<Transcript, AppError>;

    /// Whether a transcription model is downloaded and loadable.
    ///
    /// This repository query neither scans the filesystem nor loads the model.
    async fn is_ready(&self) -> Result<bool, AppError>;

    /// The model that would be used, if one is downloaded.
    async fn active_model(&self) -> Result<Option<ActiveTranscriptionModel>, AppError>;
}
