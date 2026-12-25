//! Desktop-coupled integration tests for `lattice-audio::transcription`.
//!
//! Exercises transcription status against the real SQLite
//! `DownloadedModelRepository` and the ignored Whisper → ContentExtractionAdapter
//! → MetadataExtractor end-to-end ingest test.

use std::path::PathBuf;
use std::sync::Arc;

use crate::features::transcription::engine::WhisperTranscriptionService;
use crate::features::transcription::use_cases::GetTranscriptionStatusUseCase;
use crate::infrastructure::persistence::repositories::downloaded_models::DownloadedModelRepository;
use lattice_core::application::ports::TranscriptionPort;
use lattice_core::domain::models::curated::VOICE_TRANSCRIPTION_MODEL_ID;
use lattice_core::shared::persistence::Database;

async fn empty_pool() -> sqlx::SqlitePool {
    lattice_core::shared::testing::sqlite::migrated_in_memory()
        .await
        .unwrap()
}

#[tokio::test]
async fn reports_not_ready_without_a_model() {
    let pool = empty_pool().await;
    let port = Arc::new(WhisperTranscriptionService::new(
        Arc::new(DownloadedModelRepository::new(Database::new(pool))),
        Arc::default(),
    )) as Arc<dyn TranscriptionPort>;

    let status = GetTranscriptionStatusUseCase::new(port)
        .execute()
        .await
        .unwrap();

    assert!(!status.model_ready);
    assert_eq!(status.model_name, None);
    assert_eq!(status.model_id, None);
}

#[tokio::test]
async fn offers_the_small_model_for_a_voice_conversation() {
    let pool = empty_pool().await;
    let port = Arc::new(WhisperTranscriptionService::new(
        Arc::new(DownloadedModelRepository::new(Database::new(pool))),
        Arc::default(),
    )) as Arc<dyn TranscriptionPort>;

    let status = GetTranscriptionStatusUseCase::new(port)
        .execute()
        .await
        .unwrap();

    assert_eq!(status.voice_model.model_id, VOICE_TRANSCRIPTION_MODEL_ID);
    assert_eq!(status.voice_model.model_name, "Whisper Tiny");
    assert!(status.voice_model.download_bytes > 0.0);
    assert_eq!(status.voice_model.license, "MIT");
}

/// The ingest path end to end: adapter → transcript text with `[m:ss–m:ss]`
/// markers → `extract_section` turning a chunk of that text back into a
/// "m:ss–m:ss" range for `Chunk.section`.
#[test]
#[ignore = "needs a downloaded whisper model; set LATTICE_WHISPER_E2E_DIR + LATTICE_WHISPER_E2E_AUDIO"]
fn ingest_path_produces_timestamped_sections() {
    use crate::features::indexing::content_extraction_adapter::ContentExtractionAdapter;
    use crate::infrastructure::services::metadata_extraction::MetadataExtractor;
    use lattice_core::application::ports::content_extraction_port::ContentExtractionPort;

    let env_path = |key: &str| {
        PathBuf::from(
            std::env::var(key)
                .unwrap_or_else(|_| panic!("{key} must be set for the whisper e2e test")),
        )
    };
    let model_dir = env_path("LATTICE_WHISPER_E2E_DIR");
    let audio_path = env_path("LATTICE_WHISPER_E2E_AUDIO");

    let port = lattice_audio::transcription::engine::whisper::direct_whisper_port(model_dir);
    let adapter = ContentExtractionAdapter::with_transcription(port);

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let extracted = runtime
        .block_on(adapter.extract_content(&audio_path))
        .expect("audio extraction failed");

    assert!(
        extracted.mime_type.starts_with("audio/"),
        "expected an audio mime type, got {}",
        extracted.mime_type
    );

    let marker =
        lazy_regex::regex!(r"\[\d{1,2}:\d{2}(?::\d{2})?\u{2013}\d{1,2}:\d{2}(?::\d{2})?\]");
    assert!(
        marker.is_match(&extracted.text),
        "no [m:ss–m:ss] marker in the extracted text: {}",
        extracted.text
    );
    assert!(
        extracted.text.to_lowercase().contains("brown fox"),
        "extracted text is missing the speech: {}",
        extracted.text
    );

    let section = MetadataExtractor::new()
        .extract_section(&extracted.text)
        .expect("extract_section returned None for transcript text");
    let span = lazy_regex::regex!(r"^\d{1,2}:\d{2}(?::\d{2})?\u{2013}\d{1,2}:\d{2}(?::\d{2})?$");
    assert!(
        span.is_match(&section),
        "section {section:?} is not a m:ss–m:ss range"
    );
}
