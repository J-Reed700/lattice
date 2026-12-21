//! Cross-feature encrypted backup & disaster-recovery vertical-slice tests.
//!
//! Populates a real migrated app data directory (indexed documents + content-
//! addressed blobs + FTS5 chunks, a journal/daily note, a conversation with
//! user/assistant messages, and custom settings), seals an encrypted
//! `.lattice-backup` archive (Argon2id + ChaCha20-Poly1305 STREAM), verifies
//! wrong-passphrase, ciphertext-tamper, and header-AAD-tamper rejection without
//! corrupting the target database, and proves 100% data fidelity after restoring
//! into a fresh target directory.

use std::collections::HashMap;
use std::io::Cursor;
use std::path::Path;
use std::sync::Arc;

use lattice::features::backup::archive::config::ArchiveConfig;
use lattice::features::backup::archive::crypto::Argon2Params;
use lattice::features::backup::archive::format::{self, ArchiveError, CIPHER_ID, COMPRESSION_ID};
use lattice::features::backup::archive::key_store::MasterKeyStore;
use lattice::features::backup::archive::restore::{
    ArchiveRestorer, RestoreOutcome, REEMBED_MARKER,
};
use lattice::features::backup::archive::service::ArchiveService;
use lattice::features::backup::archive::writer::ArchiveWriter;
use lattice::features::backup::dto::WordConfirmationDto;
use lattice::features::conversation::dto::{
    CreateConversationRequestDto, GetConversationMessagesRequestDto, GetConversationRequestDto,
};
use lattice::features::conversation::plugin_impl::{
    create_conversation_impl, get_conversation_impl, get_conversation_messages_impl,
};
use lattice::features::daily_notes::commands::{
    create_workspace_note_impl, list_workspace_notes_impl, update_workspace_note_impl,
};
use lattice::features::daily_notes::dto::CreateWorkspaceNoteRequestDto;
use lattice::features::embedding::llama_cpp::{
    EmbeddingHeader, EmbeddingLaunch, EmbeddingServerStarter,
};
use lattice::features::indexing::dto::{ChunkingStrategyDto, IndexFileRequestDto};
use lattice::features::model_management::commands_extra::set_active_embedding_model_impl;
use lattice::features::search::engine::bm25::BM25Search;
use lattice::features::settings::repository::SettingsRepository;
use lattice::infrastructure::llama_server::RunningLlamaServer;
use lattice::infrastructure::setup::database::setup_database;
use lattice::Container;
use lattice_core::application::contracts::settings::SettingsDto;
use lattice_core::application::ports::settings_port::MockSettingsRepository;
use lattice_core::application::ports::SettingsRepositoryPort;
use lattice_core::domain::models::downloaded::{DownloadedModel, ModelLocation};
use lattice_core::shared::ipc::ApiError;
use serde_json::{json, Value};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

const EMBED_MODEL_ID: &str = "backup-slice-embed";
const EMBED_API_KEY: &str = "backup-slice-embed-key";
const EMBED_DIM: usize = 32;
const BACKUP_PASSPHRASE: &str = "aurora-veraguas-412-passphrase";

fn is_aead_tamper_error(res: &Result<RestoreOutcome, ArchiveError>) -> bool {
    matches!(
        res,
        Err(ArchiveError::Io(io_err))
            if io_err.kind() == std::io::ErrorKind::InvalidData
                && io_err.to_string().contains("failed authentication")
    )
}

fn api_error(error: ApiError) -> Box<dyn std::error::Error + Send + Sync> {
    format!("{:?}: {}", error.code, error.message).into()
}

struct DeterministicEmbedResponder;

impl DeterministicEmbedResponder {
    fn embed_text(text: &str) -> Vec<f32> {
        let mut vec = vec![0.0_f32; EMBED_DIM];
        let mut count = 0usize;
        for token in text
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
        {
            let lower = token.to_ascii_lowercase();
            let mut hash: u64 = 14_695_981_039_346_656_037;
            for byte in lower.as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(1_099_511_628_211);
            }
            let bucket = usize::try_from(hash % (EMBED_DIM as u64)).unwrap_or(0);
            if let Some(slot) = vec.get_mut(bucket) {
                *slot += 1.0;
                count += 1;
            }
        }
        if count == 0 {
            if let Some(first) = vec.first_mut() {
                *first = 1.0;
            }
        }
        let norm: f32 = vec.iter().map(|v| v * v).sum::<f32>().sqrt();
        if norm > 0.0 {
            for value in &mut vec {
                *value /= norm;
            }
        }
        vec
    }
}

impl Respond for DeterministicEmbedResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let parsed = serde_json::from_slice::<Value>(&request.body).unwrap_or(Value::Null);
        let inputs: Vec<String> = parsed
            .get("input")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let data: Vec<Value> = inputs
            .iter()
            .enumerate()
            .map(|(index, text)| {
                json!({
                    "index": index,
                    "object": "embedding",
                    "embedding": Self::embed_text(text),
                })
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({
            "model": EMBED_MODEL_ID,
            "object": "list",
            "usage": {
                "prompt_tokens": inputs.len() * 8,
                "total_tokens": inputs.len() * 8,
            },
            "data": data,
        }))
    }
}

struct TokenizeResponder;

impl Respond for TokenizeResponder {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let parsed = serde_json::from_slice::<Value>(&request.body).unwrap_or(Value::Null);
        let content = parsed
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let token_count = content.split_whitespace().count().saturating_add(2);
        ResponseTemplate::new(200).set_body_json(json!({
            "tokens": vec![1u32; token_count],
        }))
    }
}

struct MockEmbeddingStarter {
    endpoint: String,
}

#[async_trait::async_trait]
impl EmbeddingServerStarter for MockEmbeddingStarter {
    async fn header(&self, _gguf: &Path) -> Option<EmbeddingHeader> {
        Some(EmbeddingHeader {
            architecture: Some("qwen3".to_owned()),
            trained_tokens: Some(8_192),
            dimension: Some(EMBED_DIM as u32),
            pooling_type: Some(3),
            file_type: Some(1),
        })
    }

    async fn accelerated(&self) -> bool {
        false
    }

    async fn start(
        &self,
        _launch: &EmbeddingLaunch,
    ) -> lattice_core::shared::error::Result<Arc<RunningLlamaServer>> {
        Ok(Arc::new(RunningLlamaServer::new(
            self.endpoint.clone(),
            EMBED_API_KEY,
            None,
            Arc::new(|| true),
        )))
    }
}

fn isolated_key_store(service_tag: &str, app_data_dir: &Path) -> Arc<MasterKeyStore> {
    Arc::new(MasterKeyStore::with_service(
        format!("tech.lattice.test.{service_tag}"),
        app_data_dir.to_path_buf(),
        false,
    ))
}

async fn start_mock_embed_server() -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/health"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"status": "ok"})))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/tokenize"))
        .respond_with(TokenizeResponder)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1/embeddings"))
        .respond_with(DeterministicEmbedResponder)
        .mount(&server)
        .await;
    server
}

async fn index_source_file(
    container: &Container,
    staging_dir: &Path,
    filename: &str,
    contents: &str,
) -> TestResult<(String, String)> {
    std::fs::create_dir_all(staging_dir)?;
    let file_path = staging_dir.join(filename);
    std::fs::write(&file_path, contents)?;
    let response = container
        .index_file_use_case()
        .execute(IndexFileRequestDto {
            path: file_path.to_string_lossy().into_owned(),
            chunking_strategy: ChunkingStrategyDto::Semantic { max_tokens: 512 },
            tags: None,
            metadata: None,
            space_id: None,
        })
        .await?;
    assert!(
        response.chunks_created > 0,
        "indexed document {filename} should produce chunks"
    );
    Ok((response.document_id, response.file_path))
}

#[tokio::test]
async fn encrypted_backup_rejects_tampering_and_restores_full_cross_feature_state() -> TestResult {
    // --- 1. Populate a real migrated source app data directory ---
    let source_dir = tempfile::Builder::new()
        .prefix("lattice-backup-source-")
        .tempdir()?;
    let source_root = source_dir.path().canonicalize()?;
    let source_app_data = source_root.join("app-data");
    std::fs::create_dir_all(&source_app_data)?;

    let mut custom_settings = SettingsDto::default();
    custom_settings.ui.theme = "dark".to_owned();
    custom_settings.ui.font_size = 18;
    custom_settings.ui.results_per_page = 25;
    custom_settings.llm.model = "archive-custom-model".to_owned();
    custom_settings.llm.temperature = 0.35;
    custom_settings.vault.enabled = false;

    let source_settings_repo = Arc::new(SettingsRepository::new(source_app_data.clone()).await?);
    source_settings_repo.save_all(&custom_settings).await?;

    let source_db_path = source_app_data.join("lattice.db");
    let source_conn = setup_database(source_db_path.clone()).await?;
    let source_db = source_conn.database().clone();

    let embed_server = start_mock_embed_server().await;
    let source_container = Container::new(
        source_db.clone(),
        None,
        &custom_settings.llm.ollama_url,
        &custom_settings.llm.model,
        source_app_data.clone(),
        Arc::default(),
    )
    .await?
    .with_embedding_starter(Arc::new(MockEmbeddingStarter {
        endpoint: embed_server.uri(),
    }));

    let gguf_path = source_root.join("backup-embed.gguf");
    std::fs::write(&gguf_path, b"GGUF-BACKUP-SLICE-EMBEDDER-V1")?;
    let gguf_size = i64::try_from(std::fs::metadata(&gguf_path)?.len())?;
    let embed_model = DownloadedModel::new(
        uuid::Uuid::new_v4().to_string(),
        EMBED_MODEL_ID.to_owned(),
        EMBED_MODEL_ID.to_owned(),
        ModelLocation::LocalFile { path: gguf_path },
        gguf_size,
        "qwen3".to_owned(),
        None,
    )?;
    source_container
        .downloaded_models()
        .save(&embed_model)
        .await?;
    set_active_embedding_model_impl(&source_container, EMBED_MODEL_ID).await?;
    let _ = source_container.get_or_load_embedding().await?;

    // Index 2 real documents into SQLite (documents, text_chunks, FTS5) + library blobs.
    let staging = source_root.join("staging");
    let doc1_text = "# Orbital Mechanics Brief\n\n\
        The Hohmann transfer trajectory uses a periapsis altitude of 412 kilometers \
        paired with the Zephry-7 apogee kick motor for circularization.\n";
    let doc2_text = "# Botanical Expedition Notes\n\n\
        Endemic cloud-forest orchid Epidendrum montanum was catalogued at 2,480 meters \
        along the Veraguas ridge transect.\n";

    let (doc1_id, doc1_lib_path) = index_source_file(
        &source_container,
        &staging,
        "orbital-mechanics-brief.md",
        doc1_text,
    )
    .await?;
    let (doc2_id, doc2_lib_path) = index_source_file(
        &source_container,
        &staging,
        "botanical-expedition-notes.md",
        doc2_text,
    )
    .await?;

    let source_docs = source_container
        .document_repository()
        .list_metadata()
        .await?;
    let source_checksums: HashMap<String, String> = source_docs
        .iter()
        .map(|doc| (doc.id().to_string(), doc.checksum().as_str().to_owned()))
        .collect();
    let doc1_checksum = source_checksums
        .get(&doc1_id)
        .cloned()
        .ok_or("missing checksum for doc1")?;
    let doc2_checksum = source_checksums
        .get(&doc2_id)
        .cloned()
        .ok_or("missing checksum for doc2")?;

    // Create a real conversation with user + assistant messages and document references.
    let conv_created = create_conversation_impl(
        CreateConversationRequestDto {
            title: "Expedition Telemetry & Flora".to_owned(),
            system_prompt: Some("Cite expedition logs precisely.".to_owned()),
        },
        &source_container,
    )
    .await
    .map_err(api_error)?;
    let conv_id = conv_created.conversation.id;

    let conv_service = source_container.conversation_service();
    let user_msg = conv_service
        .add_user_message(
            &conv_id,
            "Summarize the Zephry-7 periapsis altitude and Veraguas orchid elevation.".to_owned(),
            16,
        )
        .await?;
    let assistant_metadata = json!({
        "sources": [{
            "documentId": doc1_id,
            "citationId": 1,
            "fileName": "orbital-mechanics-brief.md",
        }],
        "customTag": "durability-check",
    })
    .to_string();
    let assistant_msg = conv_service
        .add_assistant_message_with_metadata(
            &conv_id,
            "Zephry-7 operates from a 412 km periapsis, while Epidendrum montanum was logged at 2,480 meters.".to_owned(),
            22,
            Some(assistant_metadata.clone()),
        )
        .await?;
    conv_service
        .add_document_reference(&conv_id, doc1_id.clone(), None, Some(0.95))
        .await?;

    // Create a real journal / daily note with rich markdown content and links.
    let note_title = "Field Expedition Journal · Day 12";
    let note_markdown = "## Observations\n\n\
        Confirmed **Zephry-7** periapsis parameters and **Epidendrum montanum** specimens.\n\n\
        - [x] Verify encrypted archive checksums\n\
        - [ ] Re-verify barometric ridge logs";
    let mut note = create_workspace_note_impl(
        &source_container,
        CreateWorkspaceNoteRequestDto {
            title: Some(note_title.to_owned()),
            journal_id: None,
        },
    )
    .await?;
    note.content = note_markdown.to_owned();
    note.linked_document_ids = vec![doc1_id.clone(), doc2_id.clone()];
    note.linked_conversation_ids = vec![conv_id.clone()];
    let saved_note = update_workspace_note_impl(&source_container, note).await?;
    let note_id = saved_note.id.clone();

    // --- 2. Create a real encrypted backup archive with a passphrase ---
    let source_files_root = lattice_core::shared::fs::roots::library_root()?;
    let source_web_archive_root = source_root.join("web-archive");
    assert!(
        Path::new(&doc1_lib_path).exists() && Path::new(&doc2_lib_path).exists(),
        "imported content-addressed blobs must exist before backup"
    );

    let backup_dest = tempfile::Builder::new()
        .prefix("lattice-backup-dest-")
        .tempdir()?;
    let source_key_store = isolated_key_store("slice-source", &source_app_data);
    let source_settings_port: Arc<dyn SettingsRepositoryPort> = source_settings_repo.clone();
    let archive_service = ArchiveService::new(
        Arc::new(ArchiveWriter::new(
            source_db.clone(),
            source_app_data.clone(),
            Arc::clone(&source_settings_port),
            Arc::clone(&source_key_store),
            Some(source_files_root.clone()),
            Some(source_web_archive_root.clone()),
        )),
        Arc::new(ArchiveRestorer::new(
            source_db.clone(),
            source_db_path.clone(),
            source_app_data.clone(),
            source_settings_port,
            Arc::clone(&source_key_store),
            Some(source_files_root.clone()),
            Some(source_web_archive_root),
        )),
        source_key_store,
        source_app_data.clone(),
        source_app_data.clone(),
    )
    .with_argon2_params(Argon2Params::for_tests());

    let setup = archive_service.begin_setup().await?;
    let mut confirmations = Vec::with_capacity(setup.confirm_indices.len());
    for &idx in &setup.confirm_indices {
        let word = setup
            .recovery_words
            .get(usize::try_from(idx)?)
            .ok_or("confirm index out of recovery_words bounds")?
            .clone();
        confirmations.push(WordConfirmationDto { index: idx, word });
    }
    let status = archive_service
        .confirm_setup(confirmations, Some(BACKUP_PASSPHRASE.to_owned()))
        .await?;
    assert!(status.configured);
    assert!(status.has_passphrase);
    assert!(status.recovery_confirmed);

    archive_service
        .set_destination(backup_dest.path().to_path_buf())
        .await?;

    assert!(
        std::fs::read_to_string(source_app_data.join("settings.json"))?.contains("\"dark\""),
        "source settings.json must retain custom theme before backup"
    );
    let archive_run = archive_service.create_now().await?;
    assert!(archive_run.size > 0);
    let archive_filename = archive_run
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or("archive path has no UTF-8 filename")?;
    assert!(format::is_archive_file_name(archive_filename));

    // Verify plaintext archive header declares Argon2id passphrase slot + ChaCha20-Poly1305 STREAM.
    let archive_bytes = std::fs::read(&archive_run.path)?;
    let (parsed_header, parsed_aad) = format::read_header(&mut Cursor::new(&archive_bytes))?;
    assert_eq!(parsed_header.cipher, CIPHER_ID);
    assert_eq!(parsed_header.compression, COMPRESSION_ID);
    assert!(parsed_header.envelope.has_passphrase_slot());
    assert!(parsed_header.envelope.has_recovery_slot());

    // --- 3. Verify wrong-passphrase, ciphertext-tamper, and header-AAD-tamper rejection ---
    let target_dir = tempfile::Builder::new()
        .prefix("lattice-backup-target-")
        .tempdir()?;
    let target_root = target_dir.path().canonicalize()?;
    let target_app_data = target_root.join("app-data");
    let target_files_root = target_root.join("files-library");
    let target_web_archive_root = target_root.join("web-archive");
    std::fs::create_dir_all(&target_app_data)?;

    let target_db_path = target_app_data.join("lattice.db");
    let target_conn = setup_database(target_db_path.clone()).await?;
    let target_db = target_conn.database().clone();

    // Seed a sentinel conversation in the fresh target DB to prove failed
    // restore attempts never corrupt or replace target state.
    let sentinel_container = Container::new(
        target_db.clone(),
        None,
        &SettingsDto::default().llm.ollama_url,
        &SettingsDto::default().llm.model,
        target_app_data.clone(),
        Arc::default(),
    )
    .await?;
    let sentinel_conv = create_conversation_impl(
        CreateConversationRequestDto {
            title: "Pre-Restore Sentinel".to_owned(),
            system_prompt: None,
        },
        &sentinel_container,
    )
    .await
    .map_err(api_error)?;
    let sentinel_id = sentinel_conv.conversation.id;
    // Remove default settings.json created by sentinel_container so we simulate
    // a clean install and prove archived settings.json restores cleanly.
    let target_settings_path = target_app_data.join("settings.json");
    if target_settings_path.exists() {
        std::fs::remove_file(&target_settings_path)?;
    }

    let target_key_store = isolated_key_store("slice-target", &target_app_data);
    let restorer = ArchiveRestorer::new(
        target_db.clone(),
        target_db_path.clone(),
        target_app_data.clone(),
        Arc::new(MockSettingsRepository::new()),
        Arc::clone(&target_key_store),
        Some(target_files_root.clone()),
        Some(target_web_archive_root),
    );

    // 3a. Missing secret on a fresh device prompts cleanly.
    assert!(matches!(
        restorer.restore(&archive_run.path, None).await?,
        RestoreOutcome::NeedsSecret
    ));

    // 3b. Wrong passphrase is rejected with ArchiveError::WrongSecret.
    let wrong_secret = restorer
        .restore(&archive_run.path, Some("wrong-passphrase-never-works"))
        .await;
    assert!(
        matches!(wrong_secret, Err(ArchiveError::WrongSecret)),
        "wrong passphrase must fail with ArchiveError::WrongSecret, got: {wrong_secret:?}"
    );
    assert!(
        get_conversation_impl(
            GetConversationRequestDto {
                conversation_id: sentinel_id.clone(),
            },
            &sentinel_container,
        )
        .await
        .map_err(api_error)?
        .conversation
        .is_some(),
        "wrong passphrase must leave target database untouched"
    );

    // 3c. Flipping a byte in the ciphertext fails ChaCha20-Poly1305 AEAD authentication.
    let tampered_ct_path = target_root.join("tampered-ciphertext.lattice-backup");
    let mut ct_bytes = archive_bytes.clone();
    let last_byte = ct_bytes
        .last_mut()
        .ok_or("archive bytes unexpectedly empty")?;
    *last_byte ^= 0x01;
    std::fs::write(&tampered_ct_path, &ct_bytes)?;

    let tampered_ct_res = restorer
        .restore(&tampered_ct_path, Some(BACKUP_PASSPHRASE))
        .await;
    assert!(
        is_aead_tamper_error(&tampered_ct_res),
        "ciphertext bit-flip must fail AEAD authentication, got: {tampered_ct_res:?}"
    );

    // 3d. Modifying a valid JSON byte in the plaintext header fails AEAD associated-data check.
    let tampered_hdr_path = target_root.join("tampered-header.lattice-backup");
    let mut hdr_bytes = archive_bytes.clone();
    let needle = b"\"created_at\":\"";
    let header_slice = hdr_bytes
        .get(..parsed_aad.len())
        .ok_or("header AAD exceeds archive size")?;
    let created_pos = header_slice
        .windows(needle.len())
        .position(|window| window == needle)
        .ok_or("could not find created_at in archive header JSON")?;
    let year_digit_idx = created_pos + needle.len();
    if let Some(digit) = hdr_bytes.get_mut(year_digit_idx) {
        *digit = if *digit == b'2' { b'3' } else { b'2' };
    }
    std::fs::write(&tampered_hdr_path, &hdr_bytes)?;

    let tampered_hdr_res = restorer
        .restore(&tampered_hdr_path, Some(BACKUP_PASSPHRASE))
        .await;
    assert!(
        is_aead_tamper_error(&tampered_hdr_res),
        "header AAD tampering must fail AEAD authentication, got: {tampered_hdr_res:?}"
    );

    // Target DB must STILL contain our intact sentinel after all failed attempts.
    assert!(
        get_conversation_impl(
            GetConversationRequestDto {
                conversation_id: sentinel_id.clone(),
            },
            &sentinel_container,
        )
        .await
        .map_err(api_error)?
        .conversation
        .is_some(),
        "tampered archives must never corrupt target database state"
    );
    assert!(
        !target_files_root.exists(),
        "failed restores must not place files into target library"
    );

    // Drop sentinel_container and remove any default settings.json before simulating
    // a clean-install restore so restore_settings_file copies archived settings.json.
    drop(sentinel_container);
    if target_settings_path.exists() {
        std::fs::remove_file(&target_settings_path)?;
    }

    // --- 4. Restore into the fresh target directory with the real passphrase ---
    let outcome = restorer
        .restore(&archive_run.path, Some(BACKUP_PASSPHRASE))
        .await?;
    let RestoreOutcome::Restored {
        restart_required,
        reembed_required,
        files_restored,
        ..
    } = outcome
    else {
        return Err(format!("expected RestoreOutcome::Restored, got {outcome:?}").into());
    };
    assert!(restart_required);
    assert!(reembed_required);
    assert_eq!(
        files_restored, 2,
        "both imported library blobs should be restored"
    );
    assert!(target_app_data.join(REEMBED_MARKER).exists());
    assert!(target_key_store.load()?.is_some());
    assert!(
        ArchiveConfig::load(&target_app_data).await?.is_some(),
        "adopted archive config should be saved on restored machine"
    );

    // Verify restored content-addressed blobs match source bytes verbatim.
    let restored_blob1 = target_files_root
        .join(&doc1_checksum)
        .join("orbital-mechanics-brief.md");
    let restored_blob2 = target_files_root
        .join(&doc2_checksum)
        .join("botanical-expedition-notes.md");
    assert_eq!(std::fs::read_to_string(&restored_blob1)?, doc1_text);
    assert_eq!(std::fs::read_to_string(&restored_blob2)?, doc2_text);

    // --- 5. Re-open the restored DB & verify 100% cross-feature data fidelity ---
    let restored_settings = SettingsRepository::new(target_app_data.clone())
        .await?
        .get_all()
        .await?;
    assert_eq!(restored_settings.ui.theme, "dark");
    assert_eq!(restored_settings.ui.font_size, 18);
    assert_eq!(restored_settings.ui.results_per_page, 25);
    assert_eq!(restored_settings.llm.model, "archive-custom-model");
    assert!((restored_settings.llm.temperature - 0.35).abs() < 1e-5);

    let restored_conn = setup_database(target_db_path).await?;
    let restored_db = restored_conn.database().clone();
    let restored_container = Container::new(
        restored_db.clone(),
        None,
        &restored_settings.llm.ollama_url,
        &restored_settings.llm.model,
        target_app_data,
        Arc::default(),
    )
    .await?;

    // 5a. Document list fidelity.
    let restored_docs = restored_container
        .document_repository()
        .list_metadata()
        .await?;
    assert_eq!(restored_docs.len(), 2);
    let restored_doc_ids: Vec<String> = restored_docs
        .iter()
        .map(|doc| doc.id().to_string())
        .collect();
    assert!(restored_doc_ids.contains(&doc1_id));
    assert!(restored_doc_ids.contains(&doc2_id));

    // 5b. Real FTS5 / BM25 search queries on the restored database.
    let bm25 = BM25Search::new(restored_db.clone());
    let orbital_hits = bm25.search("Zephry", 10).await?;
    assert!(
        orbital_hits.iter().any(|hit| {
            hit.document_id == doc1_id
                && hit
                    .content
                    .as_deref()
                    .is_some_and(|text| text.contains("412 kilometers"))
        }),
        "FTS5 search on restored DB must match doc1 passage: {orbital_hits:?}"
    );
    let botanical_hits = bm25.search("Epidendrum montanum", 10).await?;
    assert!(
        botanical_hits.iter().any(|hit| {
            hit.document_id == doc2_id
                && hit
                    .content
                    .as_deref()
                    .is_some_and(|text| text.contains("2,480 meters"))
        }),
        "FTS5 search on restored DB must match doc2 passage: {botanical_hits:?}"
    );

    // 5c. Journal / daily note fidelity.
    let restored_notes = list_workspace_notes_impl(&restored_container, None).await?;
    assert_eq!(restored_notes.len(), 1);
    let restored_note = restored_container.workspace_note(&note_id).await?;
    assert_eq!(restored_note.title, note_title);
    assert_eq!(restored_note.content, note_markdown);
    assert_eq!(
        restored_note.linked_document_ids,
        vec![doc1_id.clone(), doc2_id.clone()]
    );
    assert_eq!(restored_note.linked_conversation_ids, vec![conv_id.clone()]);

    // 5d. Conversation & messages fidelity (and sentinel replacement).
    let restored_sentinel = get_conversation_impl(
        GetConversationRequestDto {
            conversation_id: sentinel_id,
        },
        &restored_container,
    )
    .await
    .map_err(api_error)?;
    assert!(
        restored_sentinel.conversation.is_none(),
        "pre-restore sentinel must be replaced by the restored snapshot"
    );

    let restored_conv = get_conversation_impl(
        GetConversationRequestDto {
            conversation_id: conv_id.clone(),
        },
        &restored_container,
    )
    .await
    .map_err(api_error)?
    .conversation
    .ok_or("restored conversation missing")?;
    assert_eq!(restored_conv.title, "Expedition Telemetry & Flora");
    assert_eq!(
        restored_conv.system_prompt.as_deref(),
        Some("Cite expedition logs precisely.")
    );

    let restored_messages = get_conversation_messages_impl(
        GetConversationMessagesRequestDto {
            conversation_id: conv_id,
        },
        &restored_container,
    )
    .await
    .map_err(api_error)?;
    assert_eq!(restored_messages.total, 2);
    let restored_user = restored_messages
        .messages
        .first()
        .ok_or("missing restored user message")?;
    let restored_assistant = restored_messages
        .messages
        .get(1)
        .ok_or("missing restored assistant message")?;
    assert_eq!(restored_user.id, user_msg.id);
    assert_eq!(restored_user.role, "user");
    assert_eq!(restored_user.content, user_msg.content);
    assert_eq!(restored_assistant.id, assistant_msg.id);
    assert_eq!(restored_assistant.role, "assistant");
    assert_eq!(restored_assistant.content, assistant_msg.content);
    assert_eq!(
        restored_assistant.metadata.as_deref(),
        Some(assistant_metadata.as_str())
    );

    source_conn.database().close().await;
    restored_conn.database().close().await;
    Ok(())
}
