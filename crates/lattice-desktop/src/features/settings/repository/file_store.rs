//! The settings file on disk: atomic writes, corrupt-file quarantine and migration.
use super::{
    resolve_out_of_range_values, SettingsFile, SettingsRepository, SETTINGS_FILE_NAME,
    SETTINGS_VERSION, TEMP_SUFFIX,
};
use lattice_core::application::ports::llm_port::RemoteServer;
use lattice_core::shared::error::{AppError, Result};
use std::path::PathBuf;
use tokio::fs;
use tokio::io::AsyncWriteExt;

/// Where a settings file written before auth header values moved to the
/// keyring kept them. The settings types have no field for them any more, so
/// they are read and carried only as raw JSON.
const LEGACY_SECRET_PATHS: [(RemoteServer, &str); 2] = [
    (RemoteServer::Ollama, "/settings/llm/ollamaAuthHeaderValue"),
    (
        RemoteServer::LlamaCpp,
        "/settings/llm/llamaCpp/authHeaderValue",
    ),
];

/// The non-blank legacy values in a raw settings file.
pub(super) fn legacy_secrets(raw: &serde_json::Value) -> Vec<(RemoteServer, &'static str, String)> {
    LEGACY_SECRET_PATHS
        .iter()
        .filter_map(|(server, path)| {
            let value = raw.pointer(path)?.as_str()?.trim();
            (!value.is_empty()).then(|| (*server, *path, value.to_owned()))
        })
        .collect()
}

impl SettingsRepository {
    /// The settings file as untyped JSON, when it exists and parses.
    pub(super) async fn read_raw_settings(&self) -> Option<serde_json::Value> {
        let content = fs::read_to_string(&self.settings_path).await.ok()?;
        serde_json::from_str(&content).ok()
    }

    /// Read raw settings text, retrying briefly on transient Windows file-sharing
    /// or lock violations (e.g. antivirus scanners) before surfacing the error.
    #[cfg(windows)]
    async fn read_settings_string(&self) -> std::io::Result<String> {
        const WINDOWS_SHARING_RETRIES: usize = 5;

        let mut attempt = 0usize;
        loop {
            match fs::read_to_string(&self.settings_path).await {
                Ok(content) => return Ok(content),
                Err(err)
                    if is_transient_sharing_error(&err) && attempt < WINDOWS_SHARING_RETRIES =>
                {
                    attempt += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(
                        10_u64.saturating_mul(attempt as u64),
                    ))
                    .await;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// Read raw settings text from disk.
    #[cfg(not(windows))]
    async fn read_settings_string(&self) -> std::io::Result<String> {
        fs::read_to_string(&self.settings_path).await
    }

    /// Read settings file from disk without mutating while unlocked.
    ///
    /// - Valid settings at the current version return immediately without taking
    ///   `write_lock`.
    /// - Non-`NotFound`, non-`InvalidData` I/O errors propagate immediately
    ///   without quarantining or overwriting `settings.json`.
    /// - Missing files (`NotFound`), invalid UTF-8 (`InvalidData`), corrupt JSON,
    ///   or older schema versions acquire `write_lock` and re-read inside
    ///   [`Self::read_settings_file_locked`] so concurrent readers/writers never
    ///   race over quarantine, migration, or default initialization.
    pub(super) async fn read_settings_file(&self) -> Result<SettingsFile> {
        match self.read_settings_string().await {
            Ok(content) => {
                if let Ok(mut settings_file) = serde_json::from_str::<SettingsFile>(&content) {
                    if settings_file.version >= SETTINGS_VERSION {
                        resolve_out_of_range_values(&mut settings_file.settings);
                        return Ok(settings_file);
                    }
                }
            }
            Err(e)
                if !matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::InvalidData
                ) =>
            {
                return Err(AppError::Storage(format!(
                    "Failed to read settings file: {e}"
                )));
            }
            Err(_) => {}
        }

        let _guard = self.write_lock.lock().await;
        self.read_settings_file_locked().await
    }

    /// Read settings file while the caller already holds `self.write_lock`.
    ///
    /// Falls back to defaults only on `ErrorKind::NotFound`, quarantines and
    /// replaces on invalid UTF-8 (`ErrorKind::InvalidData`) or invalid JSON,
    /// migrates older versions, and propagates all other I/O errors untouched.
    pub(super) async fn read_settings_file_locked(&self) -> Result<SettingsFile> {
        let mut settings_file = match self.read_settings_string().await {
            Ok(content) => match serde_json::from_str::<SettingsFile>(&content) {
                Ok(settings_file) => {
                    if settings_file.version < SETTINGS_VERSION {
                        self.migrate_settings(settings_file).await?
                    } else {
                        settings_file
                    }
                }
                Err(e) => {
                    // Preserve the unparseable file before falling back —
                    // it is the only copy of the user's configuration.
                    self.quarantine_corrupt_settings(&e.to_string()).await;
                    let defaults = SettingsFile::default();
                    self.write_settings_file(&defaults).await?;
                    defaults
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!("Creating default settings file: {}", e);
                let defaults = SettingsFile::default();
                self.write_settings_file(&defaults).await?;
                defaults
            }
            Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
                self.quarantine_corrupt_settings(&format!("invalid UTF-8: {e}"))
                    .await;
                let defaults = SettingsFile::default();
                self.write_settings_file(&defaults).await?;
                defaults
            }
            Err(e) => {
                return Err(AppError::Storage(format!(
                    "Failed to read settings file: {e}"
                )));
            }
        };

        resolve_out_of_range_values(&mut settings_file.settings);

        Ok(settings_file)
    }

    /// Write settings file to disk using atomic write.
    ///
    /// Writes to a temporary file first, then renames to ensure atomicity.
    /// This prevents corruption if the application crashes during write.
    ///
    /// The temp filename is unique per write. A single shared `settings.tmp`
    /// is not safe: `File::create` truncates, so a second writer can truncate
    /// and rewrite the temp file while the first sits between `sync_all` and
    /// `rename`, renaming half-written JSON into place. That torn file then
    /// fails to parse on the next read.
    ///
    /// A plaintext header value the file still holds, because the keyring has
    /// not accepted it yet, is carried over so an unrelated save cannot lose
    /// it.
    pub(super) async fn write_settings_file(&self, settings_file: &SettingsFile) -> Result<()> {
        let mut value = serde_json::to_value(settings_file)
            .map_err(|e| AppError::Serialization(format!("Failed to serialize settings: {}", e)))?;
        if let Some(raw) = self.read_raw_settings().await {
            for (_, path, secret) in legacy_secrets(&raw) {
                let Some((parent, key)) = path.rsplit_once('/') else {
                    continue;
                };
                if let Some(serde_json::Value::Object(target)) = value.pointer_mut(parent) {
                    target.insert(key.to_owned(), serde_json::Value::String(secret));
                }
            }
        }
        let json = serde_json::to_string_pretty(&value)
            .map_err(|e| AppError::Serialization(format!("Failed to serialize settings: {}", e)))?;
        self.write_json(&json).await
    }

    /// As [`Self::write_settings_file`], dropping any legacy header value.
    pub(super) async fn write_settings_file_without_legacy(
        &self,
        settings_file: &SettingsFile,
    ) -> Result<()> {
        let json = serde_json::to_string_pretty(settings_file)
            .map_err(|e| AppError::Serialization(format!("Failed to serialize settings: {}", e)))?;
        self.write_json(&json).await
    }

    async fn write_json(&self, json: &str) -> Result<()> {
        let temp_path = self.unique_temp_path();

        // Scoped so the handle is closed before the rename; create with
        // owner-only permissions on Unix so legacy plaintext auth headers are
        // never briefly world-readable.
        let write_result: Result<()> = async {
            let mut options = fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            let mut file = options.open(&temp_path).await.map_err(|e| {
                AppError::Storage(format!("Failed to create temp settings file: {}", e))
            })?;

            file.write_all(json.as_bytes()).await.map_err(|e| {
                AppError::Storage(format!("Failed to write temp settings file: {}", e))
            })?;

            // Ensure all data is flushed to disk
            file.sync_all().await.map_err(|e| {
                AppError::Storage(format!("Failed to sync temp settings file: {}", e))
            })?;
            Ok(())
        }
        .await;

        if let Err(err) = write_result {
            let _ = fs::remove_file(&temp_path).await;
            return Err(err);
        }

        // Atomic rename - this is the critical operation
        if let Err(e) = fs::rename(&temp_path, &self.settings_path).await {
            // Don't leave the temp file behind on a failed rename.
            let _ = fs::remove_file(&temp_path).await;
            return Err(AppError::Storage(format!(
                "Failed to rename settings file: {}",
                e
            )));
        }

        Ok(())
    }

    /// A temp path unique to this write, alongside the real settings file so
    /// the rename stays within one filesystem.
    fn unique_temp_path(&self) -> PathBuf {
        let file_name = self
            .settings_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| SETTINGS_FILE_NAME.to_string());
        let unique = format!(".{}.{}{}", file_name, uuid::Uuid::new_v4(), TEMP_SUFFIX);
        match self.settings_path.parent() {
            Some(dir) => dir.join(unique),
            None => PathBuf::from(unique),
        }
    }

    /// Move an unparseable settings file aside instead of destroying it.
    ///
    /// Overwriting with defaults is unrecoverable: vault path, indexed
    /// folders, model roles and privacy flags are all gone with no copy. A
    /// parse failure is not proof the contents are worthless — a hand-edit
    /// typo, a torn write, or a field from a newer version all land here.
    async fn quarantine_corrupt_settings(&self, reason: &str) {
        let stamp = chrono::Utc::now().format("%Y%m%dT%H%M%SZ");
        let quarantine = self
            .settings_path
            .with_extension(format!("json.corrupt-{}", stamp));

        match fs::rename(&self.settings_path, &quarantine).await {
            Ok(()) => tracing::error!(
                original = %self.settings_path.display(),
                preserved_at = %quarantine.display(),
                reason,
                "Settings file could not be parsed; preserved a copy and continuing with defaults. \
                 Recover values from the preserved file."
            ),
            Err(e) => tracing::error!(
                original = %self.settings_path.display(),
                error = %e,
                reason,
                "Settings file could not be parsed AND could not be preserved; \
                 continuing with defaults"
            ),
        }
    }

    /// Migrate settings from older version to current version.
    async fn migrate_settings(&self, mut settings_file: SettingsFile) -> Result<SettingsFile> {
        tracing::info!(
            "Migrating settings from version {} to {}",
            settings_file.version,
            SETTINGS_VERSION
        );

        if settings_file.version < 2 {
            release_untouched_vector_compression(&mut settings_file.settings);
            release_untouched_answer_sampling(&mut settings_file.settings);
        }
        if settings_file.version < 3 {
            release_untouched_rerank_candidates(&mut settings_file.settings);
        }
        settings_file.version = SETTINGS_VERSION;

        self.write_settings_file(&settings_file).await?;

        Ok(settings_file)
    }
}

/// Version 1 stored vectors at 256 dims and i8 by default; version 2 stores
/// them at full precision. A document still on the old default never chose
/// compression, so it takes the new one (the index rebuilds on the next
/// start); any other setting is kept.
fn release_untouched_vector_compression(
    settings: &mut lattice_core::application::contracts::settings::SettingsDto,
) {
    use lattice_core::application::contracts::settings::{
        VectorIndexCompressionModeDto, VectorQuantizationDto,
    };

    let stored = &mut settings.search.vector_index_compression;
    if stored.mode == VectorIndexCompressionModeDto::Truncated
        && stored.dims == 256
        && stored.quantization == VectorQuantizationDto::I8
    {
        stored.mode = VectorIndexCompressionModeDto::None;
    }
}

/// Versions 1 and 2 judged 48 reranking candidates by default; version 3
/// judges the whole 64-candidate pool the rank fusion was measured on. A
/// document still on 48 never chose it, so it moves; any other count stays.
fn release_untouched_rerank_candidates(
    settings: &mut lattice_core::application::contracts::settings::SettingsDto,
) {
    const OLD_RERANK_MAX_CANDIDATES: u32 = 48;

    let tuning = &mut settings.search.retrieval_tuning;
    if tuning.rerank_max_candidates == OLD_RERANK_MAX_CANDIDATES {
        tuning.rerank_max_candidates =
            lattice_core::application::contracts::settings::RetrievalTuningSettingsDto::default()
                .rerank_max_candidates;
    }
}

/// Version 1 sampled answers at top-p 0.9, top-k 40 and repeat penalty 1.1;
/// version 2 uses the Qwen 3.5 card's non-thinking profile (0.8, 20, 1.0,
/// with a presence penalty of 1.5 that older documents fill in on read).
/// Temperature was 0.7 in both. A value still exactly on the old default was
/// never tuned, so it moves; any other value was someone's choice and stays.
fn release_untouched_answer_sampling(
    settings: &mut lattice_core::application::contracts::settings::SettingsDto,
) {
    const OLD_TOP_P: f32 = 0.9;
    const OLD_TOP_K: i32 = 40;
    const OLD_REPEAT_PENALTY: f32 = 1.1;

    let defaults = lattice_core::application::contracts::settings::LLMSettingsDto::default();
    let stored = &mut settings.llm;
    if stored.top_p == OLD_TOP_P {
        stored.top_p = defaults.top_p;
    }
    if stored.top_k == OLD_TOP_K {
        stored.top_k = defaults.top_k;
    }
    if stored.repeat_penalty == OLD_REPEAT_PENALTY {
        stored.repeat_penalty = defaults.repeat_penalty;
    }
}

#[cfg(windows)]
fn is_transient_sharing_error(err: &std::io::Error) -> bool {
    // ERROR_SHARING_VIOLATION (32) / ERROR_LOCK_VIOLATION (33).
    matches!(err.raw_os_error(), Some(32 | 33))
}
