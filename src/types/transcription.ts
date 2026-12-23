/**
 * On-device transcription types.
 *
 * Mirrors `features/transcription/dto.rs`. Audio files are transcribed during
 * ingest.
 */

/** Whether transcription is available right now. */
export type TranscriptionStatus = import('../lib/bindings').TranscriptionStatusDto;
