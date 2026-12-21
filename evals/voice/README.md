# Voice Pipeline Eval: Technical STT WER & TTS Chunking

Offline evaluation suite for Lattice's on-device speech-to-text (Whisper) and read-aloud text-to-speech (Kokoro-82M + `speechText.ts`) pipelines.

- Dataset: [`cases-v1.json`](cases-v1.json) (18 technical dictation STT cases + 18 markdown-to-TTS chunking cases)
- Grader & validator: [`scripts/voice_eval.py`](../../scripts/voice_eval.py)
- Unit tests: [`scripts/test_voice_eval.py`](../../scripts/test_voice_eval.py)

## Alignment with Shipped Voice Components

- **Whisper STT** (`crates/lattice-desktop/src/features/transcription/engine/whisper/`): decodes 16 kHz mono PCM in 30 s mel windows with an 8-byte shingle compression-ratio check (`2.4`) to detect repetition loops. `voice_eval.py` evaluates transcripts with exact Levenshtein Word Error Rate (WER), Character Error Rate (CER), technical-term recall (with spoken-form equivalents), and the same compression-ratio loop diagnostic.
- **Kokoro TTS & Markdown Cleaning** (`src/features/speech/model/speechText.ts` + `crates/lattice-desktop/src/features/speech/engine/kokoro/mod.rs`): Kokoro's ALBERT encoder has a hard 512-position window (`MAX_PHONEMES = 510`), and `speechChunks` bounds each utterance to `max = 300` characters (`target = 220`) while stripping code blocks, citations, raw URLs, math, and markdown formatting without splitting inside decimals, version numbers, or abbreviations.

## Dataset Structure (`cases-v1.json`)

### 1. `stt_cases` (18 cases)

Technical dictation references spanning 6 categories (`rust_code`, `typescript_web`, `ai_systems`, `versions_flags`, `cli_paths`, `medical_financial`):

- Rust/TypeScript identifiers (`HashMap`, `async fn`, `tokio::spawn`, `Result<T, AppError>`, `useSyncExternalStore`, `DOMPurify`)
- Lattice/AI stack vocabulary (`llama-server`, `SQLite FTS5`, `Kokoro-82M`, `Whisper base.en`, `GGUF Q4_K_M`, `HNSW`)
- Versions, flags, and file paths (`v1.0.0`, `v2.11.0`, `--no-bundle`, `--test-threads=2`, `crates/lattice-core/src/domain/sourcing/canonical.rs`)
- Clinical, scientific, and financial numbers (`HbA1c 6.4%`, `120/80 mmHg`, `$4,680.83`, `3.75% APR`, `0.025 mol/L`, `14.2 ms`)

Each case defines `reference`, `technical_terms`, optional spoken `equivalents`, `max_wer`, and `min_term_recall`.

### 2. `tts_chunking_cases` (18 cases)

Markdown and technical assistant replies spanning 8 categories (`decimals_versions`, `abbreviations`, `code_blocks`, `citations_links`, `lists_tables`, `markdown_formatting`, `long_sentences`, `mixed_technical`).

Each case defines `markdown`, `max_chunk_chars`, `expected_prose_phrases`, `protected_tokens`, `forbidden_in_chunks`, and `expect_empty`.

## Normalization & Grading Rules

- **WER / CER**: NFKC Unicode normalization, typographic quotes/em-dashes normalized, lowercased, outer sentence punctuation (`.,!?;:"'()[]{}`) stripped per token while preserving internal dots, slashes, hyphens, `--` flags, `::`, `%`, and `$`. Exact Levenshtein edit distance divided by reference token/character length.
- **Technical-term recall**: boundary-safe matching (`(?<![a-z0-9])...(?![a-z0-9])`) against each canonical term and its accepted spoken equivalents.
- **TTS chunking integrity**: verifies zero empty chunks, every chunk `<= max_chunk_chars`, zero mid-decimal or mid-abbreviation splits, every `protected_tokens` item intact within a single chunk, zero leaked raw markdown / citation markers (`[s1]`, `[1]`, `[^1]`) / raw URLs / fenced code, and 100% prose coverage (`expected_prose_phrases`).

## CLI Usage

```sh
# Validate dataset schema, term grounding, and TTS fixture consistency
python3 scripts/voice_eval.py validate

# Grade STT transcripts JSONL (each line: {"case_id": "...", "transcript": "..."})
python3 scripts/voice_eval.py grade-stt path/to/stt-results.jsonl --out stt-report.json

# Grade TTS chunk lists JSONL (each line: {"case_id": "...", "chunks": ["..."]})
python3 scripts/voice_eval.py grade-tts path/to/tts-results.jsonl --out tts-report.json

# Print aggregate summary from a graded report JSON
python3 scripts/voice_eval.py summary stt-report.json

# Run unit tests
python3 -m unittest discover -s scripts -p 'test_voice_eval.py'
```
