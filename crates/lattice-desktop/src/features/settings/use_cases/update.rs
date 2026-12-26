use crate::infrastructure::security::InputValidator;
use lattice_core::application::contracts::settings::{
    SettingsCategory, SettingsDto, UpdateSettingsRequestDto,
};
use lattice_core::application::ports::{
    NoopSettingsSideEffects, SettingsRepositoryPort, SettingsSideEffectsPort,
};
use lattice_core::domain::models::model_ref::ModelRef;
use lattice_core::shared::error::{AppError, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use url::Url;

pub struct UpdateSettingsUseCase {
    repository: Arc<dyn SettingsRepositoryPort>,
    side_effects: Arc<dyn SettingsSideEffectsPort>,
    app_data_dir: Option<PathBuf>,
}

impl UpdateSettingsUseCase {
    pub fn new(repository: Arc<dyn SettingsRepositoryPort>) -> Self {
        Self {
            repository,
            side_effects: Arc::new(NoopSettingsSideEffects),
            app_data_dir: None,
        }
    }

    pub fn with_side_effects(
        repository: Arc<dyn SettingsRepositoryPort>,
        side_effects: Arc<dyn SettingsSideEffectsPort>,
    ) -> Self {
        Self {
            repository,
            side_effects,
            app_data_dir: None,
        }
    }

    pub fn with_app_data_dir(mut self, app_data_dir: PathBuf) -> Self {
        self.app_data_dir = Some(app_data_dir);
        self
    }

    pub async fn execute(&self, request: UpdateSettingsRequestDto) -> Result<SettingsDto> {
        // Validate before merge so hostile values never reach the repository.
        validate_security_constraints(&request, self.app_data_dir.as_deref())?;

        let previous = self.repository.get_all().await.ok();
        let previous_vault_enabled = previous.as_ref().map(|s| s.vault.enabled).unwrap_or(false);

        // Pre-flight vault writability and sensitive-root confinement on enable flip.
        if let Some(proposed) = compute_proposed_vault(&request, previous.as_ref()) {
            if !previous_vault_enabled && proposed.enabled {
                if !proposed.vault_path.trim().is_empty() {
                    InputValidator::new()
                        .validate_directory_path_with_app_data(
                            &proposed.vault_path,
                            false,
                            self.app_data_dir.as_deref(),
                        )
                        .map_err(|e| AppError::InvalidInput(format!("Invalid vaultPath: {e}")))?;
                }
                self.side_effects
                    .check_vault_enable(&proposed.vault_path)
                    .await?;
            }
        }

        let updated_settings = self
            .repository
            .update(request.category, request.updates.clone())
            .await?;

        let validation = updated_settings.validate();
        if !validation.valid {
            return Err(AppError::InvalidInput(format!(
                "Settings validation failed: {:?}",
                validation.errors
            )));
        }

        // `repository.update()` already persisted, under its write lock.
        // Saving again here re-ran the whole write outside that lock, which
        // widened the window for a concurrent update to be lost.

        // Side effects after persist. Best-effort — failures don't roll
        // back already-committed settings.
        let hints =
            lattice_core::application::ports::settings_side_effects_port::SettingsTransitionHints {
                vault_just_enabled: !previous_vault_enabled && updated_settings.vault.enabled,
                previous_llm: previous.map(|settings| settings.llm),
            };
        self.side_effects
            .on_settings_updated(request.category, hints)
            .await;

        Ok(updated_settings)
    }

    pub async fn update_category(
        &self,
        category: SettingsCategory,
        updates: std::collections::HashMap<String, serde_json::Value>,
    ) -> Result<SettingsDto> {
        let request = UpdateSettingsRequestDto {
            category: Some(category),
            updates,
        };
        self.execute(request).await
    }

    pub async fn update_global(
        &self,
        updates: std::collections::HashMap<String, serde_json::Value>,
    ) -> Result<SettingsDto> {
        let request = UpdateSettingsRequestDto {
            category: None,
            updates,
        };
        self.execute(request).await
    }
}

fn validate_security_constraints(
    request: &UpdateSettingsRequestDto,
    app_data_dir: Option<&Path>,
) -> Result<()> {
    match request.category {
        Some(SettingsCategory::Llm) => {
            if let Some(url) = request
                .updates
                .get("llamaCpp")
                .and_then(|v| v.get("url"))
                .and_then(|v| v.as_str())
            {
                validate_http_url(url).map_err(AppError::InvalidInput)?;
            }
            if let Some(value) = request.updates.get("ollamaUrl") {
                if let Some(url) = value.as_str() {
                    validate_http_url(url).map_err(AppError::InvalidInput)?;
                }
            }
            // Shape only: whether the model still exists (or, for a cloud
            // Verifier, has a key) is answered when a job asks for it, with
            // the real state.
            for key in ["learningModel", "verifierModel", "utilityModel"] {
                if let Some(value) = request.updates.get(key).filter(|value| !value.is_null()) {
                    serde_json::from_value::<ModelRef>(value.clone()).map_err(|_| {
                        AppError::InvalidInput(format!("{key} is not a model reference"))
                    })?;
                }
            }
        }
        Some(SettingsCategory::Indexing) => {
            if let Some(value) = request.updates.get("indexedPaths") {
                validate_indexed_paths_payload(value, app_data_dir)?;
            }
        }
        Some(SettingsCategory::Vault) => {
            if let Some(value) = request.updates.get("vaultPath") {
                validate_vault_path_payload(value, app_data_dir)?;
            }
        }
        None => {
            if let Some(llm) = request.updates.get("llm") {
                if let Some(url) = llm
                    .get("llamaCpp")
                    .and_then(|v| v.get("url"))
                    .and_then(|v| v.as_str())
                {
                    validate_http_url(url).map_err(AppError::InvalidInput)?;
                }
                if let Some(url) = llm.get("ollamaUrl").and_then(|v| v.as_str()) {
                    validate_http_url(url).map_err(AppError::InvalidInput)?;
                }
            }
            if let Some(indexing) = request.updates.get("indexing") {
                if let Some(paths) = indexing.get("indexedPaths") {
                    validate_indexed_paths_payload(paths, app_data_dir)?;
                }
            }
            if let Some(vault) = request.updates.get("vault") {
                if let Some(path) = vault.get("vaultPath") {
                    validate_vault_path_payload(path, app_data_dir)?;
                }
            }
        }
        _ => {}
    }

    Ok(())
}

struct ProposedVault {
    enabled: bool,
    vault_path: String,
}

/// Returns `None` for updates that can't affect vault config.
fn compute_proposed_vault(
    request: &UpdateSettingsRequestDto,
    previous: Option<&SettingsDto>,
) -> Option<ProposedVault> {
    let prev_enabled = previous.map(|s| s.vault.enabled).unwrap_or(false);
    let prev_path = previous
        .map(|s| s.vault.vault_path.clone())
        .unwrap_or_default();

    match request.category {
        Some(SettingsCategory::Vault) => {
            let enabled = request
                .updates
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(prev_enabled);
            let vault_path = request
                .updates
                .get("vaultPath")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(prev_path);
            Some(ProposedVault {
                enabled,
                vault_path,
            })
        }
        None => {
            let vault = request.updates.get("vault")?;
            let enabled = vault
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(prev_enabled);
            let vault_path = vault
                .get("vaultPath")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .unwrap_or(prev_path);
            Some(ProposedVault {
                enabled,
                vault_path,
            })
        }
        Some(_) => None,
    }
}

fn validate_vault_path_payload(
    value: &serde_json::Value,
    app_data_dir: Option<&Path>,
) -> Result<()> {
    let path_str = value
        .as_str()
        .ok_or_else(|| AppError::InvalidInput("vaultPath must be a string".to_string()))?;

    if path_str.is_empty() {
        return Ok(());
    }

    InputValidator::new()
        .validate_directory_path_with_app_data(path_str, false, app_data_dir)
        .map_err(|e| AppError::InvalidInput(format!("Invalid vaultPath: {e}")))?;

    Ok(())
}

fn validate_indexed_paths_payload(
    value: &serde_json::Value,
    app_data_dir: Option<&Path>,
) -> Result<()> {
    let arr = value.as_array().ok_or_else(|| {
        AppError::InvalidInput("indexedPaths must be an array of absolute path strings".to_string())
    })?;

    let validator = InputValidator::new();
    for entry in arr {
        let path_str = entry.as_str().ok_or_else(|| {
            AppError::InvalidInput("indexedPaths entries must be strings".to_string())
        })?;
        validator
            .validate_directory_path_with_app_data(path_str, false, app_data_dir)
            .map_err(|e| AppError::InvalidInput(format!("Invalid path in indexedPaths: {e}")))?;
    }

    Ok(())
}

fn validate_http_url(url_str: &str) -> std::result::Result<(), String> {
    let url = Url::parse(url_str).map_err(|e| format!("Invalid URL: {e}"))?;

    if url.scheme() != "http" && url.scheme() != "https" {
        return Err("URL must use http:// or https://".to_string());
    }

    if !url.username().is_empty() || url.password().is_some() {
        return Err("URL must not contain username or password".to_string());
    }

    let host = url.host_str().ok_or("URL must have a valid host")?;
    if host.is_empty() {
        return Err("URL must have a non-empty host".to_string());
    }

    if let Some(port) = url.port() {
        if port == 0 {
            return Err("Invalid port number".to_string());
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::application::ports::MockSettingsRepository;
    use lattice_core::shared::testing::paths as test_paths;
    use serde_json::json;
    use std::collections::HashMap;

    #[tokio::test]
    async fn test_ssrf_authority_component_attack_rejected() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert("ollamaUrl".to_string(), json!("http://localhost@evil.com"));

        let result = use_case
            .update_category(SettingsCategory::Llm, updates)
            .await;
        assert!(
            result.is_err(),
            "SSRF authority-component attack must be rejected"
        );
    }

    #[tokio::test]
    async fn test_ssrf_credentials_in_url_rejected() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert(
            "ollamaUrl".to_string(),
            json!("https://admin:password@internal.host"),
        );

        let result = use_case
            .update_category(SettingsCategory::Llm, updates)
            .await;
        assert!(result.is_err(), "Credentials in URL must be rejected");
    }

    #[tokio::test]
    async fn test_ssrf_file_protocol_rejected() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert("ollamaUrl".to_string(), json!("file:///etc/passwd"));

        let result = use_case
            .update_category(SettingsCategory::Llm, updates)
            .await;
        assert!(result.is_err(), "file:// scheme must be rejected");
    }

    #[tokio::test]
    async fn test_valid_ollama_url_accepted() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert("ollamaUrl".to_string(), json!("http://localhost:11434"));

        let result = use_case
            .update_category(SettingsCategory::Llm, updates)
            .await
            .expect("valid URL should be accepted");

        assert_eq!(result.llm.ollama_url, "http://localhost:11434");
    }

    #[tokio::test]
    async fn learning_model_must_be_a_model_reference_or_null() {
        let use_case = UpdateSettingsUseCase::new(Arc::new(MockSettingsRepository::new()));
        let update = |value: serde_json::Value| {
            let updates = HashMap::from([("learningModel".to_string(), value)]);
            use_case.update_category(SettingsCategory::Llm, updates)
        };

        for malformed in [
            json!("local:qwen"),
            json!({"kind": "local"}),
            json!({"kind": "cloud", "provider": "acme", "model": "x"}),
        ] {
            assert!(
                matches!(update(malformed.clone()).await, Err(AppError::InvalidInput(message))
                    if message == "learningModel is not a model reference"),
                "{malformed} is refused before anything is written"
            );
        }

        let set = update(json!({"kind": "local", "model_id": "qwen3.5-27b"}))
            .await
            .expect("a model reference is accepted");
        assert_eq!(
            set.llm.learning_model,
            Some(ModelRef::Local {
                model_id: "qwen3.5-27b".into()
            })
        );
        let cleared = update(serde_json::Value::Null)
            .await
            .expect("null clears the Learning model");
        assert_eq!(cleared.llm.learning_model, None);
    }

    #[tokio::test]
    async fn verifier_model_must_be_a_model_reference_or_null() {
        let use_case = UpdateSettingsUseCase::new(Arc::new(MockSettingsRepository::new()));
        let update = |value: serde_json::Value| {
            let updates = HashMap::from([("verifierModel".to_string(), value)]);
            use_case.update_category(SettingsCategory::Llm, updates)
        };

        for malformed in [
            json!("cloud:anthropic/claude-x"),
            json!({"kind": "cloud", "provider": "acme", "model": "x"}),
        ] {
            assert!(
                matches!(update(malformed.clone()).await, Err(AppError::InvalidInput(message))
                    if message == "verifierModel is not a model reference"),
                "{malformed} is refused before anything is written"
            );
        }

        let set = update(json!({"kind": "cloud", "provider": "anthropic", "model": "claude-x"}))
            .await
            .expect("a cloud model reference is accepted for the Verifier");
        assert_eq!(
            set.llm.verifier_model,
            Some(ModelRef::Cloud {
                provider: lattice_core::domain::models::model_ref::CloudProvider::Anthropic,
                model: "claude-x".into()
            })
        );
        let cleared = update(serde_json::Value::Null)
            .await
            .expect("null clears the Verifier model");
        assert_eq!(cleared.llm.verifier_model, None);
    }

    #[tokio::test]
    async fn utility_model_must_be_a_model_reference_or_null() {
        let use_case = UpdateSettingsUseCase::new(Arc::new(MockSettingsRepository::new()));
        let update = |value: serde_json::Value| {
            let updates = HashMap::from([("utilityModel".to_string(), value)]);
            use_case.update_category(SettingsCategory::Llm, updates)
        };

        assert!(
            matches!(update(json!("llama_cpp:remote.gguf")).await, Err(AppError::InvalidInput(message))
                if message == "utilityModel is not a model reference"),
            "a malformed reference is refused before anything is written"
        );

        let set = update(json!({"kind": "llama_cpp", "model": "remote.gguf"}))
            .await
            .expect("a llama.cpp reference is accepted for Utility");
        assert_eq!(
            set.llm.utility_model,
            Some(ModelRef::LlamaCpp {
                model: "remote.gguf".into()
            })
        );
        let cleared = update(serde_json::Value::Null)
            .await
            .expect("null clears the Utility model");
        assert_eq!(cleared.llm.utility_model, None);
    }

    #[tokio::test]
    async fn test_path_traversal_in_indexed_paths_rejected() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert(
            "indexedPaths".to_string(),
            // Host-absolute apart from the traversal, so the rejection comes
            // from the `..` components rather than from the path failing to
            // look absolute on this platform.
            json!([test_paths::abs_str("Users/example/../../etc")]),
        );

        let result = use_case
            .update_category(SettingsCategory::Indexing, updates)
            .await;
        assert!(
            result.is_err(),
            "CWE-22 path traversal must be rejected at the use-case layer"
        );
    }

    #[tokio::test]
    async fn test_relative_path_in_indexed_paths_rejected() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert("indexedPaths".to_string(), json!(["Documents/folder"]));

        let result = use_case
            .update_category(SettingsCategory::Indexing, updates)
            .await;
        assert!(result.is_err(), "Relative paths must be rejected");
    }

    #[tokio::test]
    async fn test_indexed_paths_must_be_array_of_strings() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert("indexedPaths".to_string(), json!("/just/a/string"));

        let result = use_case
            .update_category(SettingsCategory::Indexing, updates)
            .await;
        assert!(
            result.is_err(),
            "Non-array payload should be rejected with a clear message"
        );
    }

    #[tokio::test]
    async fn test_valid_absolute_paths_accepted() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        // Absolute in the host's spelling: a `/`-rooted string is not an
        // absolute path on Windows, so the validator rejected it and the test
        // was asserting acceptance of something no platform accepted.
        updates.insert(
            "indexedPaths".to_string(),
            json!([
                test_paths::abs_str("Users/example/Documents"),
                test_paths::abs_str("Users/example/Projects"),
            ]),
        );

        let result = use_case
            .update_category(SettingsCategory::Indexing, updates)
            .await
            .expect("valid absolute paths must be accepted");

        assert_eq!(result.indexing.indexed_paths.len(), 2);
    }

    #[tokio::test]
    async fn test_global_update_still_checks_ollama_url() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert(
            "llm".to_string(),
            json!({ "ollamaUrl": "http://localhost@evil.com" }),
        );

        let result = use_case.update_global(updates).await;
        assert!(
            result.is_err(),
            "global update must not bypass SSRF check on nested ollamaUrl"
        );
    }

    // SSRF and path-traversal regression tests.

    #[tokio::test]
    async fn audit_p03_side_effects_fire_on_successful_update() {
        use lattice_core::application::ports::settings_side_effects_port::RecordingSettingsSideEffects;

        let repository = Arc::new(MockSettingsRepository::new());
        let side_effects = Arc::new(RecordingSettingsSideEffects::new());
        let use_case = UpdateSettingsUseCase::with_side_effects(repository, side_effects.clone());

        let mut updates = HashMap::new();
        updates.insert("temperature".to_string(), json!(0.5));
        let request = UpdateSettingsRequestDto {
            category: Some(SettingsCategory::Llm),
            updates,
        };

        use_case
            .execute(request)
            .await
            .expect("update should succeed");

        let calls = side_effects.calls();
        assert_eq!(
            calls,
            vec![Some(SettingsCategory::Llm)],
            "side effect must fire exactly once with the updated category"
        );
    }

    #[tokio::test]
    async fn enabling_the_vault_is_refused_when_its_folder_fails_the_pre_flight() {
        use lattice_core::application::ports::settings_side_effects_port::SettingsTransitionHints;

        struct RefuseVaultFolder;

        #[async_trait::async_trait]
        impl SettingsSideEffectsPort for RefuseVaultFolder {
            async fn on_settings_updated(
                &self,
                _category: Option<SettingsCategory>,
                _hints: SettingsTransitionHints,
            ) {
            }

            async fn check_vault_enable(&self, _vault_path: &str) -> Result<()> {
                Err(AppError::InvalidInput("vault folder refused".to_string()))
            }
        }

        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::with_side_effects(
            repository.clone(),
            Arc::new(RefuseVaultFolder),
        );

        let mut updates = HashMap::new();
        updates.insert("enabled".to_string(), json!(true));
        updates.insert("vaultPath".to_string(), json!(""));
        let result = use_case
            .update_category(SettingsCategory::Vault, updates)
            .await;

        assert!(
            matches!(&result, Err(AppError::InvalidInput(message)) if message == "vault folder refused"),
            "the pre-flight error is the update's error (got {result:?})"
        );
        let stored = repository.get_all().await.expect("settings stay readable");
        assert!(!stored.vault.enabled, "a refused update writes nothing");
    }

    #[tokio::test]
    async fn audit_p03_side_effects_skipped_on_validation_failure() {
        use lattice_core::application::ports::settings_side_effects_port::RecordingSettingsSideEffects;

        let repository = Arc::new(MockSettingsRepository::new());
        let side_effects = Arc::new(RecordingSettingsSideEffects::new());
        let use_case = UpdateSettingsUseCase::with_side_effects(repository, side_effects.clone());

        // Path-traversal payload — rejected before repository write.
        let mut updates = HashMap::new();
        updates.insert(
            "indexedPaths".to_string(),
            // Host-absolute apart from the traversal, so the rejection comes
            // from the `..` components rather than from the path failing to
            // look absolute on this platform.
            json!([test_paths::abs_str("Users/example/../../etc")]),
        );
        let request = UpdateSettingsRequestDto {
            category: Some(SettingsCategory::Indexing),
            updates,
        };

        let result = use_case.execute(request).await;
        assert!(result.is_err(), "validation should reject traversal");

        let calls = side_effects.calls();
        assert!(
            calls.is_empty(),
            "side effect must not fire when the write was rejected (got {calls:?})"
        );
    }

    #[tokio::test]
    async fn audit_p03_side_effects_carry_global_category_for_global_update() {
        use lattice_core::application::ports::settings_side_effects_port::RecordingSettingsSideEffects;

        let repository = Arc::new(MockSettingsRepository::new());
        let side_effects = Arc::new(RecordingSettingsSideEffects::new());
        let use_case = UpdateSettingsUseCase::with_side_effects(repository, side_effects.clone());

        let mut updates = HashMap::new();
        updates.insert("search".to_string(), json!({ "maxResults": 5 }));
        let request = UpdateSettingsRequestDto {
            category: None, // global
            updates,
        };

        use_case
            .execute(request)
            .await
            .expect("update should succeed");

        let calls = side_effects.calls();
        assert_eq!(
            calls,
            vec![None],
            "global update should pass None so the impl can invalidate everything"
        );
    }

    #[tokio::test]
    async fn test_global_update_still_checks_indexed_paths() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository);

        let mut updates = HashMap::new();
        updates.insert(
            "indexing".to_string(),
            json!({ "indexedPaths": [test_paths::abs_str("Users/example/../../etc")] }),
        );

        let result = use_case.update_global(updates).await;
        assert!(
            result.is_err(),
            "global update must not bypass path validation on nested indexedPaths"
        );
    }

    /// The first-run gate reads this flag instead of `localStorage`, so the
    /// category has to round-trip through the repository like any other.
    #[tokio::test]
    async fn onboarding_first_run_dismissed_round_trips() {
        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository.clone());

        let before = repository.get_all().await.expect("defaults readable");
        assert!(
            !before.onboarding.first_run_dismissed,
            "a fresh install has not dismissed first run"
        );

        let mut updates = HashMap::new();
        updates.insert("firstRunDismissed".to_string(), json!(true));

        let updated = use_case
            .update_category(SettingsCategory::Onboarding, updates)
            .await
            .expect("onboarding is a real category");

        assert!(updated.onboarding.first_run_dismissed);
        assert!(
            repository
                .get_all()
                .await
                .expect("readable")
                .onboarding
                .first_run_dismissed,
            "the flag must be persisted, not just echoed back"
        );
    }

    #[test]
    fn onboarding_parses_as_a_settings_category() {
        use std::str::FromStr;
        assert_eq!(
            SettingsCategory::from_str("onboarding").expect("known category"),
            SettingsCategory::Onboarding
        );
        assert!(SettingsCategory::all().contains(&SettingsCategory::Onboarding));
    }

    #[tokio::test]
    async fn vault_path_and_indexed_paths_reject_app_data_dir() {
        let outer = tempfile::tempdir().unwrap();
        let app_data = outer.path().join("app-data");
        let sibling_vault = outer.path().join("my-vault");
        std::fs::create_dir_all(&app_data).unwrap();
        std::fs::create_dir_all(&sibling_vault).unwrap();

        let repository = Arc::new(MockSettingsRepository::new());
        let use_case = UpdateSettingsUseCase::new(repository).with_app_data_dir(app_data.clone());

        for bad_target in [
            outer.path().to_path_buf(),
            app_data.clone(),
            app_data.join("sub"),
        ] {
            let updates = HashMap::from([(
                "vaultPath".to_string(),
                json!(bad_target.to_string_lossy().into_owned()),
            )]);
            assert!(
                use_case
                    .update_category(SettingsCategory::Vault, updates)
                    .await
                    .is_err(),
                "vaultPath must reject {} when app_data_dir is {}",
                bad_target.display(),
                app_data.display()
            );

            let idx_updates = HashMap::from([(
                "indexedPaths".to_string(),
                json!([bad_target.to_string_lossy().into_owned()]),
            )]);
            assert!(
                use_case
                    .update_category(SettingsCategory::Indexing, idx_updates)
                    .await
                    .is_err(),
                "indexedPaths must reject {} when app_data_dir is {}",
                bad_target.display(),
                app_data.display()
            );
        }

        let good_updates = HashMap::from([(
            "vaultPath".to_string(),
            json!(sibling_vault.to_string_lossy().into_owned()),
        )]);
        assert!(use_case
            .update_category(SettingsCategory::Vault, good_updates)
            .await
            .is_ok());
    }
}
