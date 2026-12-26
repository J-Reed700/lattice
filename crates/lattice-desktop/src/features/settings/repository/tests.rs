//! Tests for the settings repository.
use super::*;
use lattice_core::application::contracts::settings::VectorIndexCompressionModeDto;
use std::sync::Arc;
use tempfile::TempDir;

async fn create_test_repository() -> (SettingsRepository, TempDir) {
    let temp_dir = TempDir::new().unwrap();
    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();
    (repo, temp_dir)
}

async fn create_keyring_repository() -> (
    SettingsRepository,
    Arc<lattice_core::application::services::credentials::memory::InMemoryCredentials>,
    TempDir,
) {
    let temp_dir = TempDir::new().unwrap();
    let keyring = Arc::new(
        lattice_core::application::services::credentials::memory::InMemoryCredentials::default(),
    );
    let repo = SettingsRepository::with_credentials(temp_dir.path().to_path_buf(), keyring.clone())
        .await
        .unwrap();
    (repo, keyring, temp_dir)
}

#[tokio::test]
async fn ollama_connection_registration_survives_provider_changes_and_reopening() {
    let (repo, dir) = create_test_repository().await;
    assert!(!repo.get_all().await.unwrap().llm.ollama_configured);

    let cloud = repo
        .update(
            Some(SettingsCategory::Llm),
            HashMap::from([
                ("provider".into(), serde_json::json!("openai")),
                ("model".into(), serde_json::json!("cloud-model")),
            ]),
        )
        .await
        .unwrap();
    assert!(!cloud.llm.ollama_configured);

    for provider in ["ollama", "llamacpp", "local", "auto"] {
        let settings = repo
            .update(
                Some(SettingsCategory::Llm),
                HashMap::from([("provider".into(), serde_json::json!(provider))]),
            )
            .await
            .unwrap();
        assert!(settings.llm.ollama_configured);
    }
    let reopened = SettingsRepository::new(dir.path().to_path_buf())
        .await
        .unwrap();
    assert!(reopened.get_all().await.unwrap().llm.ollama_configured);
}

#[tokio::test]
async fn saving_ollama_defaults_registers_a_connection_without_selecting_it() {
    let (repo, _dir) = create_test_repository().await;
    let settings = repo
        .update(
            Some(SettingsCategory::Llm),
            HashMap::from([(
                "ollamaUrl".into(),
                serde_json::json!("http://localhost:11434"),
            )]),
        )
        .await
        .unwrap();
    assert!(settings.llm.ollama_configured);
    assert_eq!(settings.llm.provider, LLMProvider::Auto);
}

/// Concurrent updates to *different* categories must all survive. Before
/// the write lock, each caller read the same base state and the last
/// writer reverted every earlier one, while the UI reported success for
/// all of them.
#[tokio::test]
async fn concurrent_updates_to_distinct_categories_do_not_lose_writes() {
    let temp_dir = TempDir::new().unwrap();
    let repo = Arc::new(
        SettingsRepository::new(temp_dir.path().to_path_buf())
            .await
            .unwrap(),
    );

    let mut handles = Vec::new();

    {
        let repo = Arc::clone(&repo);
        handles.push(tokio::spawn(async move {
            let mut updates = HashMap::new();
            updates.insert("maxResults".to_string(), serde_json::json!(42));
            repo.update(Some(SettingsCategory::Search), updates).await
        }));
    }
    {
        let repo = Arc::clone(&repo);
        handles.push(tokio::spawn(async move {
            let mut updates = HashMap::new();
            updates.insert("chunkSize".to_string(), serde_json::json!(1234));
            repo.update(Some(SettingsCategory::Indexing), updates).await
        }));
    }
    {
        let repo = Arc::clone(&repo);
        handles.push(tokio::spawn(async move {
            let mut updates = HashMap::new();
            updates.insert("telemetryEnabled".to_string(), serde_json::json!(true));
            repo.update(Some(SettingsCategory::Privacy), updates).await
        }));
    }

    for handle in handles {
        handle.await.unwrap().expect("update should succeed");
    }

    let settings = repo.get_all().await.unwrap();
    assert_eq!(settings.search.max_results, 42, "search update was lost");
    assert_eq!(
        settings.indexing.chunk_size, 1234,
        "indexing update was lost"
    );
    assert!(
        settings.privacy.telemetry_enabled,
        "privacy update was lost"
    );
}

#[tokio::test]
async fn import_merges_and_keeps_stored_secrets_after_the_previous_writer_finishes() {
    use lattice_core::application::services::credentials::CredentialKey;
    let (repo, keyring, _dir) = create_keyring_repository().await;
    let mut imported = repo.get_all().await.unwrap();
    imported.llm.ollama_auth_header_name = "Authorization".into();
    imported.search.max_results = 42;

    let held = repo.write_lock.lock().await;
    let mut importing = Box::pin(repo.import_settings(imported, true));
    assert!(futures::poll!(&mut importing).is_pending());
    let mut current = repo.get_all().await.unwrap();
    current.vault.enabled = true;
    current.llm.ollama_auth_header_name = "Authorization".into();
    keyring
        .set_api_key(
            CredentialKey::OllamaAuthHeader.as_str(),
            "Bearer newly-rotated-token",
        )
        .await
        .unwrap();
    repo.persist(&current).await.unwrap();
    drop(held);

    let result = importing.await.unwrap();
    assert!(
        result.settings.vault.enabled,
        "merge must retain the preceding vault update"
    );
    assert!(
        !result.vault_just_enabled,
        "transition must use the state under the lock"
    );
    assert_eq!(result.settings.llm.ollama_auth_header_name, "Authorization");
    let saved = repo.get_all().await.unwrap();
    assert_eq!(saved.search.max_results, 42);
    assert!(saved.vault.enabled);
    assert_eq!(saved.llm.ollama_auth_header_name, "Authorization");
    assert_eq!(
        keyring.stored(CredentialKey::OllamaAuthHeader.as_str()),
        Some("Bearer newly-rotated-token".to_string())
    );
}

/// An unparseable settings file must be preserved, not overwritten. It is
/// the only copy of the user's vault path, indexed folders and model roles.
#[tokio::test]
async fn corrupt_settings_file_is_quarantined_not_destroyed() {
    let temp_dir = TempDir::new().unwrap();
    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);

    let garbage = "{ this is not valid json";
    fs::write(&settings_path, garbage).await.unwrap();

    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();
    // Reading falls back to defaults...
    let settings = repo.get_all().await.unwrap();
    assert_eq!(settings.indexing.chunk_size, 800);

    // ...but the original bytes still exist somewhere.
    let mut preserved = Vec::new();
    let mut entries = tokio::fs::read_dir(temp_dir.path()).await.unwrap();
    while let Some(entry) = entries.next_entry().await.unwrap() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.contains(".corrupt-") {
            preserved.push(tokio::fs::read_to_string(entry.path()).await.unwrap());
        }
    }

    assert_eq!(
        preserved.len(),
        1,
        "expected exactly one quarantined settings file"
    );
    assert_eq!(
        preserved[0], garbage,
        "quarantined file must hold the original bytes verbatim"
    );
}

/// Every write must use its own temp file, so a concurrent writer can't
/// truncate the file another writer is about to rename into place.
#[tokio::test]
async fn concurrent_saves_never_leave_unparseable_settings() {
    let temp_dir = TempDir::new().unwrap();
    let repo = Arc::new(
        SettingsRepository::new(temp_dir.path().to_path_buf())
            .await
            .unwrap(),
    );
    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);

    let mut handles = Vec::new();
    for i in 0..16 {
        let repo = Arc::clone(&repo);
        handles.push(tokio::spawn(async move {
            let mut updates = HashMap::new();
            updates.insert("maxResults".to_string(), serde_json::json!(i + 1));
            repo.update(Some(SettingsCategory::Search), updates).await
        }));
    }
    for handle in handles {
        handle.await.unwrap().expect("update should succeed");
    }

    let contents = fs::read_to_string(&settings_path).await.unwrap();
    serde_json::from_str::<SettingsFile>(&contents)
        .expect("settings file must remain parseable after concurrent writes");

    // And no temp files should be left lying around.
    let mut leftovers = Vec::new();
    let mut entries = tokio::fs::read_dir(temp_dir.path()).await.unwrap();
    while let Some(entry) = entries.next_entry().await.unwrap() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(TEMP_SUFFIX) {
            leftovers.push(name);
        }
    }
    assert!(
        leftovers.is_empty(),
        "temp files left behind: {:?}",
        leftovers
    );
}

#[tokio::test]
async fn test_new_repository_creates_default_settings() {
    let (repo, _temp_dir) = create_test_repository().await;

    let settings = repo.get_all().await.unwrap();

    assert_eq!(settings.indexing.chunk_size, 800);
    assert_eq!(settings.search.max_results, 10);
    assert_eq!(settings.llm.model, "llama3.2:latest");
}

#[tokio::test]
async fn test_get_category() {
    let (repo, _temp_dir) = create_test_repository().await;

    let search = repo.get_category(SettingsCategory::Search).await.unwrap();

    assert!(search.is_object());
    assert_eq!(search["maxResults"], 10);
}

#[tokio::test]
async fn test_save_and_retrieve() {
    let (repo, _temp_dir) = create_test_repository().await;

    let mut settings = repo.get_all().await.unwrap();
    settings.search.max_results = 20;

    repo.save_all(&settings).await.unwrap();

    let retrieved = repo.get_all().await.unwrap();
    assert_eq!(retrieved.search.max_results, 20);
}

#[tokio::test]
async fn test_update_category() {
    let (repo, _temp_dir) = create_test_repository().await;

    let mut updates = HashMap::new();
    updates.insert("maxResults".to_string(), serde_json::json!(30));

    let updated = repo
        .update(Some(SettingsCategory::Search), updates)
        .await
        .unwrap();

    assert_eq!(updated.search.max_results, 30);

    let retrieved = repo.get_all().await.unwrap();
    assert_eq!(retrieved.search.max_results, 30);
}

#[tokio::test]
async fn test_reset_category() {
    let (repo, _temp_dir) = create_test_repository().await;

    // Modify settings
    let mut updates = HashMap::new();
    updates.insert("maxResults".to_string(), serde_json::json!(50));
    repo.update(Some(SettingsCategory::Search), updates)
        .await
        .unwrap();

    let reset = repo.reset(Some(SettingsCategory::Search)).await.unwrap();

    assert_eq!(reset.search.max_results, 10); // Back to default
}

#[tokio::test]
async fn test_reset_all() {
    let (repo, _temp_dir) = create_test_repository().await;

    // Modify multiple categories
    let mut settings = repo.get_all().await.unwrap();
    settings.search.max_results = 50;
    settings.indexing.chunk_size = 1024;
    repo.save_all(&settings).await.unwrap();

    let reset = repo.reset(None).await.unwrap();

    assert_eq!(reset.search.max_results, 10);
    assert_eq!(reset.indexing.chunk_size, 800);
}

#[tokio::test]
async fn test_export_and_import() {
    let (repo, temp_dir) = create_test_repository().await;

    // Modify settings
    let mut settings = repo.get_all().await.unwrap();
    settings.search.max_results = 25;
    repo.save_all(&settings).await.unwrap();

    let export_path = temp_dir.path().join("export.json");
    repo.export(export_path.to_str().unwrap()).await.unwrap();

    repo.reset(None).await.unwrap();

    let imported = repo
        .import(export_path.to_str().unwrap(), false)
        .await
        .unwrap()
        .settings;

    assert_eq!(imported.search.max_results, 25);
}

#[tokio::test]
async fn export_leaves_out_auth_tokens_and_import_keeps_the_stored_ones() {
    use lattice_core::application::services::credentials::CredentialKey;
    let (repo, keyring, temp_dir) = create_keyring_repository().await;
    let mut settings = repo.get_all().await.unwrap();
    settings.llm.ollama_auth_header_name = "Authorization".to_string();
    settings.llm.llama_cpp.auth_header_name = "X-Api-Key".to_string();
    keyring
        .set_api_key(
            CredentialKey::OllamaAuthHeader.as_str(),
            "Bearer ollama-secret",
        )
        .await
        .unwrap();
    keyring
        .set_api_key(CredentialKey::LlamaCppAuthHeader.as_str(), "llama-secret")
        .await
        .unwrap();
    repo.save_all(&settings).await.unwrap();

    let export_path = temp_dir.path().join("export.json");
    repo.export(export_path.to_str().unwrap()).await.unwrap();
    let exported = fs::read_to_string(&export_path).await.unwrap();
    assert!(!exported.contains("ollama-secret"), "{exported}");
    assert!(!exported.contains("llama-secret"), "{exported}");
    assert!(exported.contains("X-Api-Key"));

    let imported = repo
        .import(export_path.to_str().unwrap(), false)
        .await
        .unwrap()
        .settings;
    assert_eq!(imported.llm.ollama_auth_header_name, "Authorization");
    assert_eq!(imported.llm.llama_cpp.auth_header_name, "X-Api-Key");
    assert_eq!(
        keyring.stored(CredentialKey::OllamaAuthHeader.as_str()),
        Some("Bearer ollama-secret".to_string())
    );
    assert_eq!(
        keyring.stored(CredentialKey::LlamaCppAuthHeader.as_str()),
        Some("llama-secret".to_string())
    );
}

#[test]
fn a_header_whose_token_is_not_here_is_dropped_on_import() {
    let mut imported = SettingsDto::default();
    imported.llm.ollama_auth_header_name = "Authorization".to_string();
    let existing = SettingsDto::default();

    drop_unbacked_header_names(&mut imported, &existing, false, false);

    assert!(imported.llm.ollama_auth_header_name.is_empty());
}

#[tokio::test]
async fn test_import_merge() {
    let (repo, temp_dir) = create_test_repository().await;

    let mut export_settings = SettingsDto::default();
    export_settings.search.max_results = 15;

    let export_path = temp_dir.path().join("export.json");
    let json = serde_json::to_string_pretty(&export_settings).unwrap();
    fs::write(&export_path, json).await.unwrap();

    // Modify local indexing settings
    let mut local_settings = repo.get_all().await.unwrap();
    local_settings.indexing.chunk_size = 1024;
    repo.save_all(&local_settings).await.unwrap();

    let merged = repo
        .import(export_path.to_str().unwrap(), true)
        .await
        .unwrap()
        .settings;

    assert_eq!(merged.search.max_results, 15);
    // Note: Current implementation replaces categories, so chunk_size will be reset
    // This is expected behavior for category-level merging
}

#[tokio::test]
async fn test_validation_on_save() {
    let (repo, _temp_dir) = create_test_repository().await;

    let mut settings = repo.get_all().await.unwrap();
    settings.indexing.chunk_size = 0; // Invalid

    let result = repo.save_all(&settings).await;

    assert!(result.is_err());
}

#[tokio::test]
async fn test_atomic_write_creates_temp_file() {
    let (repo, temp_dir) = create_test_repository().await;

    let settings = repo.get_all().await.unwrap();
    repo.save_all(&settings).await.unwrap();

    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);
    assert!(settings_path.exists());

    let temp_path = settings_path.with_extension(TEMP_SUFFIX);
    assert!(!temp_path.exists());
}

#[tokio::test]
async fn test_corrupted_file_recovery() {
    let temp_dir = TempDir::new().unwrap();
    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);

    fs::write(&settings_path, "{ corrupted json }")
        .await
        .unwrap();

    // Repository should recover with defaults
    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();

    let settings = repo.get_all().await.unwrap();
    assert_eq!(settings.indexing.chunk_size, 800); // Default value
}

#[tokio::test]
async fn test_settings_file_version() {
    let (_repo, temp_dir) = create_test_repository().await;

    let settings_path = temp_dir.path().join(SETTINGS_FILE_NAME);
    let content = fs::read_to_string(&settings_path).await.unwrap();
    let settings_file: SettingsFile = serde_json::from_str(&content).unwrap();

    assert_eq!(settings_file.version, SETTINGS_VERSION);
}

/// A version-1 document still on the old compressed default moves to full
/// precision; one that chose its own compression keeps it.
#[tokio::test]
async fn version_one_compression_default_migrates_to_full_precision() {
    for (dims, expected) in [
        (256, VectorIndexCompressionModeDto::None),
        (512, VectorIndexCompressionModeDto::Truncated),
    ] {
        let temp_dir = TempDir::new().unwrap();
        let mut settings = SettingsDto::default();
        settings.search.vector_index_compression.mode = VectorIndexCompressionModeDto::Truncated;
        settings.search.vector_index_compression.dims = dims;
        let stored = SettingsFile {
            version: 1,
            settings,
        };
        fs::write(
            temp_dir.path().join(SETTINGS_FILE_NAME),
            serde_json::to_string(&stored).unwrap(),
        )
        .await
        .unwrap();

        let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
            .await
            .unwrap();
        let migrated = repo.get_all().await.unwrap();
        assert_eq!(migrated.search.vector_index_compression.mode, expected);
        assert_eq!(migrated.search.vector_index_compression.dims, dims);

        let content = fs::read_to_string(temp_dir.path().join(SETTINGS_FILE_NAME))
            .await
            .unwrap();
        let rewritten: SettingsFile = serde_json::from_str(&content).unwrap();
        assert_eq!(rewritten.version, SETTINGS_VERSION);
    }
}

/// A version-1 document still on the old answer sampling defaults moves to the
/// card profile value by value; values someone tuned keep their numbers.
#[tokio::test]
async fn version_one_sampling_defaults_migrate_to_the_card_profile() {
    let temp_dir = TempDir::new().unwrap();
    let mut settings = SettingsDto::default();
    settings.llm.temperature = 0.4;
    settings.llm.top_p = 0.9;
    settings.llm.top_k = 40;
    settings.llm.repeat_penalty = 1.15;
    let mut stored = serde_json::to_value(SettingsFile {
        version: 1,
        settings,
    })
    .unwrap();
    // Version 1 had no presence penalty.
    stored["settings"]["llm"]
        .as_object_mut()
        .unwrap()
        .remove("presencePenalty");
    fs::write(
        temp_dir.path().join(SETTINGS_FILE_NAME),
        serde_json::to_string(&stored).unwrap(),
    )
    .await
    .unwrap();

    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();
    let llm = repo.get_all().await.unwrap().llm;
    assert_eq!(
        (
            llm.temperature,
            llm.top_p,
            llm.top_k,
            llm.repeat_penalty,
            llm.presence_penalty
        ),
        (0.4, 0.8, 20, 1.15, 1.5)
    );

    let content = fs::read_to_string(temp_dir.path().join(SETTINGS_FILE_NAME))
        .await
        .unwrap();
    let rewritten: SettingsFile = serde_json::from_str(&content).unwrap();
    assert_eq!(rewritten.version, SETTINGS_VERSION);
    assert_eq!(rewritten.settings.llm.top_k, 20);
}

/// Reranking is no longer a setting. A file saved with the old switch, on or
/// off, still loads as it is rather than being set aside as corrupt.
#[tokio::test]
async fn a_settings_file_with_the_old_reranking_switch_still_loads() {
    for switch in [true, false] {
        let temp_dir = TempDir::new().unwrap();
        let mut settings = SettingsDto::default();
        settings.search.max_results = 42;
        let mut stored = serde_json::to_value(SettingsFile {
            version: SETTINGS_VERSION,
            settings,
        })
        .unwrap();
        stored["settings"]["search"]["enableReranking"] = serde_json::json!(switch);
        fs::write(
            temp_dir.path().join(SETTINGS_FILE_NAME),
            serde_json::to_string(&stored).unwrap(),
        )
        .await
        .unwrap();

        let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
            .await
            .unwrap();

        assert_eq!(repo.get_all().await.unwrap().search.max_results, 42);
        let mut entries = fs::read_dir(temp_dir.path()).await.unwrap();
        while let Some(entry) = entries.next_entry().await.unwrap() {
            let name = entry.file_name().to_string_lossy().into_owned();
            assert!(!name.contains("corrupt"), "set aside as {name}");
        }
    }
}

/// A file saved while the unread search settings existed still loads, with
/// the settings that remain as they were.
#[tokio::test]
async fn a_settings_file_with_the_removed_search_settings_still_loads() {
    let temp_dir = TempDir::new().unwrap();
    let mut settings = SettingsDto::default();
    settings.search.max_results = 42;
    settings.search.retrieval_tuning.web_search_max_results = 9;
    let mut stored = serde_json::to_value(SettingsFile {
        version: SETTINGS_VERSION,
        settings,
    })
    .unwrap();
    stored["settings"]["indexing"]["chunkOverlap"] = serde_json::json!(120);
    stored["settings"]["indexing"]["batchSize"] = serde_json::json!(100);
    let search = &mut stored["settings"]["search"];
    search["similarityThreshold"] = serde_json::json!(0.3);
    search["hybridSearchAlpha"] = serde_json::json!(0.8);
    search["retrievalTuning"]["docShortlistCandidateMin"] = serde_json::json!(16);
    search["retrievalTuning"]["docSupportMultiHitRatioFactor"] = serde_json::json!(0.35);
    fs::write(
        temp_dir.path().join(SETTINGS_FILE_NAME),
        serde_json::to_string(&stored).unwrap(),
    )
    .await
    .unwrap();

    let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
        .await
        .unwrap();

    let search = repo.get_all().await.unwrap().search;
    assert_eq!(search.max_results, 42);
    assert_eq!(search.retrieval_tuning.web_search_max_results, 9);
}

/// A version-2 document still judging the old 48 reranking candidates moves
/// to the default pool; a count someone chose stays.
#[tokio::test]
async fn version_two_rerank_candidates_default_migrates_to_the_pool() {
    for (stored, expected) in [(48, 64), (12, 12)] {
        let temp_dir = TempDir::new().unwrap();
        let mut settings = SettingsDto::default();
        settings.search.retrieval_tuning.rerank_max_candidates = stored;
        let file = SettingsFile {
            version: 2,
            settings,
        };
        fs::write(
            temp_dir.path().join(SETTINGS_FILE_NAME),
            serde_json::to_string(&file).unwrap(),
        )
        .await
        .unwrap();

        let repo = SettingsRepository::new(temp_dir.path().to_path_buf())
            .await
            .unwrap();
        let migrated = repo.get_all().await.unwrap();
        assert_eq!(
            migrated.search.retrieval_tuning.rerank_max_candidates,
            expected
        );
    }
}

const LEGACY_OLLAMA_VALUE: &str = "Bearer legacy-ollama-secret";
const LEGACY_LLAMA_VALUE: &str = "Basic legacy-llama-secret";

/// A settings directory holding a file written before auth header values
/// moved to the keyring.
async fn legacy_settings_dir() -> TempDir {
    let dir = TempDir::new().unwrap();
    SettingsRepository::new(dir.path().to_path_buf())
        .await
        .unwrap();
    let path = dir.path().join(SETTINGS_FILE_NAME);
    let mut file: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).await.unwrap()).unwrap();
    let llm = &mut file["settings"]["llm"];
    llm["ollamaAuthHeaderName"] = "Authorization".into();
    llm["ollamaAuthHeaderValue"] = LEGACY_OLLAMA_VALUE.into();
    llm["llamaCpp"]["authHeaderName"] = "Authorization".into();
    llm["llamaCpp"]["authHeaderValue"] = LEGACY_LLAMA_VALUE.into();
    fs::write(&path, serde_json::to_string_pretty(&file).unwrap())
        .await
        .unwrap();
    dir
}

#[tokio::test]
async fn a_legacy_auth_header_value_moves_to_the_keyring_and_leaves_the_file() {
    use lattice_core::application::services::credentials::CredentialKey;
    let dir = legacy_settings_dir().await;
    let keyring = Arc::new(
        lattice_core::application::services::credentials::memory::InMemoryCredentials::default(),
    );

    let repo = SettingsRepository::with_credentials(dir.path().to_path_buf(), keyring.clone())
        .await
        .unwrap();

    assert_eq!(
        keyring.stored(CredentialKey::OllamaAuthHeader.as_str()),
        Some(LEGACY_OLLAMA_VALUE.to_string())
    );
    assert_eq!(
        keyring.stored(CredentialKey::LlamaCppAuthHeader.as_str()),
        Some(LEGACY_LLAMA_VALUE.to_string())
    );
    let on_disk = fs::read_to_string(dir.path().join(SETTINGS_FILE_NAME))
        .await
        .unwrap();
    assert!(!on_disk.contains("legacy-ollama-secret"), "{on_disk}");
    assert!(!on_disk.contains("legacy-llama-secret"), "{on_disk}");
    assert!(on_disk.contains("Authorization"), "names stay in the file");
    assert_eq!(
        repo.get_all().await.unwrap().llm.ollama_auth_header_name,
        "Authorization"
    );
}

#[tokio::test]
async fn a_legacy_value_the_keyring_refuses_stays_for_the_next_start() {
    use lattice_core::application::services::credentials::CredentialKey;
    let dir = legacy_settings_dir().await;
    let locked =
        Arc::new(lattice_core::application::services::credentials::memory::InMemoryCredentials::refusing_writes());

    let repo = SettingsRepository::with_credentials(dir.path().to_path_buf(), locked.clone())
        .await
        .unwrap();
    // An unrelated save must not be the thing that loses the secret.
    let mut settings = repo.get_all().await.unwrap();
    settings.search.max_results = 33;
    repo.save_all(&settings).await.unwrap();

    assert_eq!(
        locked.stored(CredentialKey::OllamaAuthHeader.as_str()),
        None
    );
    let on_disk = fs::read_to_string(dir.path().join(SETTINGS_FILE_NAME))
        .await
        .unwrap();
    assert!(on_disk.contains("legacy-ollama-secret"), "{on_disk}");
    assert!(on_disk.contains("legacy-llama-secret"), "{on_disk}");

    let keyring = Arc::new(
        lattice_core::application::services::credentials::memory::InMemoryCredentials::default(),
    );
    SettingsRepository::with_credentials(dir.path().to_path_buf(), keyring.clone())
        .await
        .unwrap();
    assert_eq!(
        keyring.stored(CredentialKey::OllamaAuthHeader.as_str()),
        Some(LEGACY_OLLAMA_VALUE.to_string())
    );
    let on_disk = fs::read_to_string(dir.path().join(SETTINGS_FILE_NAME))
        .await
        .unwrap();
    assert!(!on_disk.contains("legacy-ollama-secret"), "{on_disk}");
}

#[tokio::test]
async fn the_legacy_value_in_use_replaces_an_older_one_in_the_keyring() {
    use lattice_core::application::services::credentials::CredentialKey;
    let dir = legacy_settings_dir().await;
    let keyring = Arc::new(
        lattice_core::application::services::credentials::memory::InMemoryCredentials::default(),
    );
    keyring
        .set_api_key(CredentialKey::OllamaAuthHeader.as_str(), "Bearer older")
        .await
        .unwrap();

    SettingsRepository::with_credentials(dir.path().to_path_buf(), keyring.clone())
        .await
        .unwrap();

    assert_eq!(
        keyring.stored(CredentialKey::OllamaAuthHeader.as_str()),
        Some(LEGACY_OLLAMA_VALUE.to_string())
    );
}

type Keyring = lattice_core::application::services::credentials::memory::InMemoryCredentials;

/// A keyring whose first write fails, as one that was locked at startup.
struct FirstWriteFails {
    inner: Keyring,
    failed: std::sync::atomic::AtomicBool,
}

impl FirstWriteFails {
    fn new() -> Self {
        Self {
            inner: Keyring::default(),
            failed: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

#[async_trait]
impl CredentialsPort for FirstWriteFails {
    async fn set_api_key(&self, service: &str, key: &str) -> Result<()> {
        if !self.failed.swap(true, std::sync::atomic::Ordering::SeqCst) {
            return Err(AppError::Security("keyring locked".into()));
        }
        self.inner.set_api_key(service, key).await
    }
    async fn get_api_key(&self, service: &str) -> Result<Option<String>> {
        self.inner.get_api_key(service).await
    }
    async fn delete_api_key(&self, service: &str) -> Result<()> {
        self.inner.delete_api_key(service).await
    }
    async fn has_api_key(&self, service: &str) -> Result<bool> {
        self.inner.has_api_key(service).await
    }
    async fn clear_all_credentials(&self) -> Result<()> {
        self.inner.clear_all_credentials().await
    }
    async fn set_custom_endpoint(&self, endpoint: &str) -> Result<()> {
        self.inner.set_custom_endpoint(endpoint).await
    }
    async fn get_custom_endpoint(&self) -> Result<Option<String>> {
        self.inner.get_custom_endpoint().await
    }
}

/// Opens a legacy settings directory whose migration fails, stores
/// `value` for llama.cpp, then opens it again on the same keyring.
async fn store_after_a_failed_migration(value: Option<&str>) -> (TempDir, Arc<FirstWriteFails>) {
    let dir = legacy_settings_dir().await;
    let keyring = Arc::new(FirstWriteFails::new());
    let repo = SettingsRepository::with_credentials(dir.path().to_path_buf(), keyring.clone())
        .await
        .unwrap();
    repo.store_header_value(RemoteServer::LlamaCpp, value)
        .await
        .unwrap();
    SettingsRepository::with_credentials(dir.path().to_path_buf(), keyring.clone())
        .await
        .unwrap();
    (dir, keyring)
}

#[tokio::test]
async fn a_value_saved_after_a_failed_migration_survives_the_next_start() {
    use lattice_core::application::services::credentials::CredentialKey;
    let (dir, keyring) = store_after_a_failed_migration(Some("new-value")).await;

    assert_eq!(
        keyring
            .inner
            .stored(CredentialKey::LlamaCppAuthHeader.as_str()),
        Some("new-value".to_string())
    );
    let on_disk = fs::read_to_string(dir.path().join(SETTINGS_FILE_NAME))
        .await
        .unwrap();
    assert!(!on_disk.contains("legacy-llama-secret"), "{on_disk}");
}

#[tokio::test]
async fn a_value_cleared_after_a_failed_migration_stays_cleared_at_the_next_start() {
    use lattice_core::application::services::credentials::CredentialKey;
    let (dir, keyring) = store_after_a_failed_migration(None).await;

    assert_eq!(
        keyring
            .inner
            .stored(CredentialKey::LlamaCppAuthHeader.as_str()),
        None
    );
    let on_disk = fs::read_to_string(dir.path().join(SETTINGS_FILE_NAME))
        .await
        .unwrap();
    assert!(!on_disk.contains("legacy-llama-secret"), "{on_disk}");
}

#[tokio::test]
async fn deleting_llm_map_entries_removes_them_while_structured_subobjects_still_merge() {
    let (repo, dir) = create_test_repository().await;

    // Seed all three map-valued LLM collections plus a structured sub-object.
    let seeded = repo
        .update(
            Some(SettingsCategory::Llm),
            HashMap::from([
                (
                    "localModelConfigs".into(),
                    serde_json::json!({
                        "model-a": { "contextLength": 8192, "kvCacheQuantization": true },
                        "model-b": { "seed": 42 }
                    }),
                ),
                (
                    "modelWindows".into(),
                    serde_json::json!({
                        "ollama:llama3": { "contextWindow": 32768 },
                        "cloud:openai/gpt-4o": { "maxOutputTokens": 4096 }
                    }),
                ),
                (
                    "visionDeclarations".into(),
                    serde_json::json!({
                        "ollama:llava": {
                            "enabled": true,
                            "geometry": { "kind": "fixed", "side": 336, "tokens": 576 }
                        },
                        "ollama:qwen-vl": {
                            "enabled": true,
                            "geometry": { "kind": "fixed", "side": 448, "tokens": 256 }
                        }
                    }),
                ),
                (
                    "llamaCpp".into(),
                    serde_json::json!({
                        "url": "http://localhost:9090",
                        "model": "initial.gguf"
                    }),
                ),
            ]),
        )
        .await
        .unwrap();
    assert_eq!(seeded.llm.local_model_configs.len(), 2);
    assert_eq!(seeded.llm.model_windows.len(), 2);
    assert_eq!(seeded.llm.vision_declarations.len(), 2);
    assert_eq!(seeded.llm.llama_cpp.url, "http://localhost:9090");

    // Remove one entry from each map via category update, and partial-patch `llamaCpp`.
    let trimmed = repo
        .update(
            Some(SettingsCategory::Llm),
            HashMap::from([
                (
                    "localModelConfigs".into(),
                    serde_json::json!({ "model-b": { "seed": 42 } }),
                ),
                (
                    "modelWindows".into(),
                    serde_json::json!({ "cloud:openai/gpt-4o": { "maxOutputTokens": 4096 } }),
                ),
                ("visionDeclarations".into(), serde_json::json!({})),
                (
                    "llamaCpp".into(),
                    serde_json::json!({ "model": "updated.gguf" }),
                ),
            ]),
        )
        .await
        .unwrap();

    assert!(!trimmed.llm.local_model_configs.contains_key("model-a"));
    assert!(trimmed.llm.local_model_configs.contains_key("model-b"));
    assert!(!trimmed.llm.model_windows.contains_key("ollama:llama3"));
    assert!(trimmed
        .llm
        .model_windows
        .contains_key("cloud:openai/gpt-4o"));
    assert!(trimmed.llm.vision_declarations.is_empty());
    // Structured sub-objects must still partial-merge.
    assert_eq!(trimmed.llm.llama_cpp.url, "http://localhost:9090");
    assert_eq!(trimmed.llm.llama_cpp.model, "updated.gguf");

    // Global (`category: None`) updates must also clear map entries while preserving sub-object merge.
    let cleared = repo
        .update(
            None,
            HashMap::from([(
                "llm".into(),
                serde_json::json!({
                    "localModelConfigs": {},
                    "modelWindows": {},
                    "thinkingSampling": { "temperature": 0.5 }
                }),
            )]),
        )
        .await
        .unwrap();
    assert!(cleared.llm.local_model_configs.is_empty());
    assert!(cleared.llm.model_windows.is_empty());
    assert_eq!(cleared.llm.thinking_sampling.temperature, 0.5);
    assert_eq!(cleared.llm.thinking_sampling.top_p, 0.95);

    // Confirm deletion survives reload from disk.
    let reopened = SettingsRepository::new(dir.path().to_path_buf())
        .await
        .unwrap();
    let loaded = reopened.get_all().await.unwrap();
    assert!(loaded.llm.local_model_configs.is_empty());
    assert!(loaded.llm.model_windows.is_empty());
    assert!(loaded.llm.vision_declarations.is_empty());
    assert_eq!(loaded.llm.llama_cpp.url, "http://localhost:9090");
    assert_eq!(loaded.llm.llama_cpp.model, "updated.gguf");
}

/// A repository connected to `http://old:8080` with a saved header value.
async fn connected_repository() -> (
    SettingsRepository,
    Arc<lattice_core::application::services::credentials::memory::InMemoryCredentials>,
    TempDir,
) {
    let (repo, keyring, dir) = create_keyring_repository().await;
    repo.store_header_value(RemoteServer::LlamaCpp, Some("old-key"))
        .await
        .unwrap();
    save_llama_url(&repo, "http://old:8080").await;
    (repo, keyring, dir)
}

async fn save_llama_url(repo: &SettingsRepository, url: &str) {
    repo.update(
        Some(SettingsCategory::Llm),
        HashMap::from([(
            "llamaCpp".into(),
            serde_json::json!({ "url": url, "authHeaderName": "Authorization" }),
        )]),
    )
    .await
    .unwrap();
}

fn llama_value(
    keyring: &lattice_core::application::services::credentials::memory::InMemoryCredentials,
) -> Option<String> {
    use lattice_core::application::services::credentials::CredentialKey;
    keyring.stored(CredentialKey::LlamaCppAuthHeader.as_str())
}

#[tokio::test]
async fn a_new_address_does_not_get_the_old_servers_key() {
    let (repo, keyring, _dir) = connected_repository().await;
    save_llama_url(&repo, "http://old:8080/").await;
    assert_eq!(llama_value(&keyring).as_deref(), Some("old-key"));

    save_llama_url(&repo, "http://new:8080").await;
    assert_eq!(llama_value(&keyring), None);
}

/// The settings screen saves the value first and the address second.
#[tokio::test]
async fn a_key_entered_with_a_new_address_is_kept() {
    let (repo, keyring, _dir) = connected_repository().await;
    repo.store_header_value(RemoteServer::LlamaCpp, Some("new-key"))
        .await
        .unwrap();
    save_llama_url(&repo, "http://new:8080").await;
    assert_eq!(llama_value(&keyring).as_deref(), Some("new-key"));

    save_llama_url(&repo, "http://newer:8080").await;
    assert_eq!(llama_value(&keyring), None, "it was for the server before");
}
