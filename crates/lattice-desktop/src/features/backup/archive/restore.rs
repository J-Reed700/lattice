//! Reading a `.lattice-backup` back onto a machine.
//!
//! Restore is the dangerous half of the feature: it replaces the live
//! database wholesale. The order below is the design document's, and each
//! step is a gate — nothing is written anywhere until the archive has been
//! authenticated, extracted, and checked against this build's migrations.
//!
//! Merging rules are conservative on purpose. The files library is
//! content-addressed, so an existing blob is by definition the same blob and
//! is left alone. Saved web articles live in uniquely named folders, so only
//! the files missing from the web archive are copied back. A vault that
//! already has content is never written into; the restored copy lands beside
//! it. `settings.json` is only restored when the machine has none.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tracing::{debug, info, warn};

use crate::features::backup::adapter::{remove_db_wal_sidecars, roll_back_database};
use crate::features::backup::database_repository;
use lattice_core::application::ports::SettingsRepositoryPort;
use lattice_core::shared::persistence::Database;

use super::config::ArchiveConfig;
use super::crypto::{self, MasterKey};
use super::format::{self, ArchiveError, STREAM_NONCE_LEN};
use super::key_store::MasterKeyStore;
use super::placeholder::{self, FileAvailability};
use super::snapshot::{self, ExtractedPayload, ProgressEvent};
use lattice_core::domain::conversation::memory::MEMORY_SCHEMA_VERSION;

use base64::prelude::{Engine as _, BASE64_STANDARD};

mod merge;
use merge::{copy_missing_tree, copy_new_files, place_vault};

/// Marker file the app checks at startup to know derived vectors are gone.
pub const REEMBED_MARKER: &str = lattice_core::shared::constants::REEMBED_MARKER_FILE;

/// How long to let a sync client fetch an evicted archive before giving up
/// and telling the user to download it themselves. Generous on purpose: a
/// multi-gigabyte archive over a domestic uplink is the normal case, and the
/// alternative is a "try again" button the user has to keep pressing.
pub const HYDRATION_TIMEOUT: Duration = Duration::from_secs(120);

/// What a restore attempt concluded.
#[derive(Debug, Clone)]
pub enum RestoreOutcome {
    Restored {
        restart_required: bool,
        reembed_required: bool,
        vault_restored_to: Option<PathBuf>,
        files_restored: u64,
    },
    /// No usable key on this device and no secret supplied. The UI prompts
    /// for a passphrase or the recovery code and calls again.
    NeedsSecret,
    /// A cloud sync client has the file listed but not downloaded. Naming the
    /// provider is the difference between "try again later" and "open Finder
    /// and click the little cloud".
    NotHydrated(String),
}

/// Restores from an archive file. One instance per app, built in the backup DI.
pub struct ArchiveRestorer {
    database: Database,
    db_path: PathBuf,
    app_data_dir: PathBuf,
    settings_repo: Arc<dyn SettingsRepositoryPort>,
    key_store: Arc<MasterKeyStore>,
    /// Where restored blobs land. Injected for the same reason the writer
    /// injects it: a test must never write into `~/.lattice/files`.
    files_root: Option<PathBuf>,
    /// Where restored web articles land (`~/.lattice/web-archive`).
    web_archive_root: Option<PathBuf>,
}

impl ArchiveRestorer {
    pub fn new(
        database: Database,
        db_path: PathBuf,
        app_data_dir: PathBuf,
        settings_repo: Arc<dyn SettingsRepositoryPort>,
        key_store: Arc<MasterKeyStore>,
        files_root: Option<PathBuf>,
        web_archive_root: Option<PathBuf>,
    ) -> Self {
        Self {
            database,
            db_path,
            app_data_dir,
            settings_repo,
            key_store,
            files_root,
            web_archive_root,
        }
    }

    pub async fn restore(
        &self,
        source: &Path,
        secret: Option<&str>,
    ) -> Result<RestoreOutcome, ArchiveError> {
        // 1. Never *silently* block on a download. Opening a dataless
        //    placeholder would hang for as long as the sync client takes, with
        //    no way to report progress, so nudge it explicitly on a bounded
        //    clock and hand the decision back to the user if it does not land.
        match placeholder::file_availability(source) {
            FileAvailability::Placeholder { provider } => {
                // The bare product name: the UI wraps it in its own sentence.
                let name = provider
                    .map(|p| p.display_name())
                    .unwrap_or_else(|| placeholder::UNKNOWN_PROVIDER_LABEL.to_string());
                info!(
                    path = %source.display(),
                    provider = %name,
                    "backup file is not downloaded yet; asking the sync client for it"
                );
                if let Err(e) = wait_for_hydration_off_thread(source).await {
                    info!(error = %e, provider = %name, "backup file did not download in time");
                    return Ok(RestoreOutcome::NotHydrated(name));
                }
                info!(provider = %name, "backup file downloaded; continuing");
            }
            FileAvailability::Missing => {
                return Err(ArchiveError::Other(format!(
                    "no such backup file: {}",
                    source.display()
                )));
            }
            FileAvailability::Local | FileAvailability::Unknown => {}
        }

        // 2. Header first: it is plaintext, authenticated by every chunk, and
        //    carries the envelope we need to find a key.
        let (header, _aad) = read_header_from(source)?;

        // 3. A key already on this device beats asking the user for anything.
        let (master, from_secret) = match self.key_store.load()? {
            Some(key) if crypto::kcv_matches(&header.envelope, &key)? => (key, false),
            _ => match secret {
                // WrongSecret propagates: "that is not the right passphrase"
                // is a different message from "needs a secret".
                Some(secret) => {
                    let envelope = header.envelope.clone();
                    let secret = secret.to_owned();
                    let unwrapped = tokio::task::spawn_blocking(move || {
                        crypto::unwrap_master_key(&envelope, &secret)
                    })
                    .await
                    .map_err(|e| ArchiveError::Other(format!("key unwrap task failed: {e}")))??;
                    (unwrapped, true)
                }
                None => return Ok(RestoreOutcome::NeedsSecret),
            },
        };

        let scratch = ArchiveConfig::scratch_dir(&self.app_data_dir);
        let scratch_guard = super::ScratchDirGuard::new(scratch.clone());
        tokio::fs::create_dir_all(&scratch).await?;

        let outcome = self
            .restore_from_scratch(source, &header, &master, &scratch)
            .await;

        scratch_guard.cleanup_async("restore").await;

        let outcome = outcome?;

        // 4. The secret worked and this device had nothing: adopt the key so
        //    scheduled backups can resume without another prompt.
        if from_secret {
            if let Err(e) = self.adopt_key(&master, &header.envelope).await {
                warn!(error = %e, "restore succeeded but the backup key could not be saved on this device");
            }
        }

        Ok(outcome)
    }

    async fn restore_from_scratch(
        &self,
        source: &Path,
        header: &format::ArchiveHeader,
        master: &MasterKey,
        scratch: &Path,
    ) -> Result<RestoreOutcome, ArchiveError> {
        let extracted = self.extract(source, header, master, scratch).await?;

        // Refuse a snapshot from a build that knows migrations this one does
        // not: its schema would be ahead of the code about to open it.
        let info = snapshot::validate_snapshot(&extracted.db_path).await?;
        let newest_local = self.newest_local_migration().await?;
        if let (Some(snapshot_version), Some(local_version)) =
            (info.migration_version, newest_local)
        {
            if snapshot_version > local_version {
                return Err(ArchiveError::Corrupt(format!(
                    "backup was made by a newer version of Lattice (schema {snapshot_version} > {local_version}); update Lattice and try again"
                )));
            }
        }
        // The migration number cannot settle this on its own: the schema is one
        // squashed migration edited in place, so a newer build can write a
        // memory layout this one does not understand while both report the same
        // version. Checked here, against the scratch copy, because discovering
        // it after the swap means discovering it on the next turn with the
        // user's real database already replaced.
        if let Some(memory_version) = info.memory_schema_version {
            if memory_version > MEMORY_SCHEMA_VERSION {
                return Err(ArchiveError::Corrupt(format!(
                    "backup stores conversation memory in layout {memory_version}, which this \
                     version of Lattice cannot read (it understands {MEMORY_SCHEMA_VERSION}); \
                     update Lattice and try again"
                )));
            }
        }
        info!(
            documents = info.document_count,
            conversations = info.conversation_count,
            migration_version = ?info.migration_version,
            memory_tables_present = info.memory_tables_present,
            memory_schema_version = ?info.memory_schema_version,
            "snapshot validated"
        );

        // What the process that took the backup meant to do to its files is
        // no guide to them now: the database this replaces may have claimed
        // them again.
        crate::infrastructure::storage::file_intents::forget_all_in(&extracted.db_path)
            .await
            .map_err(|e| {
                ArchiveError::Database(format!(
                    "could not clear the restored database's file records: {e}"
                ))
            })?;

        let files_restored = self
            .merge_files_library(extracted.files_dir.as_deref())
            .await;
        self.merge_web_archive(extracted.web_archive_dir.as_deref())
            .await;
        self.merge_web_snapshots(extracted.web_snapshots_dir.as_deref())
            .await;
        self.merge_chat_images(extracted.chat_images_dir.as_deref())
            .await;
        self.swap_database(&extracted.db_path).await?;
        self.mark_owner_restore_pending().await;
        self.mark_reembed_required().await;

        let vault_restored_to = match self.restore_vault(extracted.vault_dir.as_deref()).await {
            Ok(placed) => placed,
            Err(error) => {
                warn!(
                    %error,
                    "database restore succeeded, but restoring the vault folder failed; \
                     continuing post-restore steps so re-embedding and key adoption still complete"
                );
                None
            }
        };
        self.restore_settings_file(extracted.settings_file.as_deref())
            .await;

        Ok(RestoreOutcome::Restored {
            restart_required: true,
            reembed_required: true,
            vault_restored_to,
            files_restored,
        })
    }

    async fn extract(
        &self,
        source: &Path,
        header: &format::ArchiveHeader,
        master: &MasterKey,
        scratch: &Path,
    ) -> Result<ExtractedPayload, ArchiveError> {
        let file_salt = BASE64_STANDARD
            .decode(&header.file_salt)
            .map_err(|e| ArchiveError::Corrupt(format!("bad file salt: {e}")))?;
        let stream_nonce: [u8; STREAM_NONCE_LEN] = BASE64_STANDARD
            .decode(&header.stream_nonce)
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| ArchiveError::Corrupt("bad stream nonce".to_string()))?;
        let file_key = crypto::derive_file_key(master, &file_salt)?;
        let chunk_size = header.chunk_size as usize;

        let source = source.to_path_buf();
        let dest = scratch.join("payload");
        tokio::task::spawn_blocking(move || {
            // Re-open and re-parse so the reader sits exactly at the first
            // chunk and the associated data is the bytes actually on disk.
            let mut file = std::fs::File::open(&source)?;
            let (_, aad) = format::read_header(&mut file)?;
            let reader = crypto::DecryptingReader::new(
                std::io::BufReader::new(file),
                &file_key,
                &stream_nonce,
                &aad,
                chunk_size,
            )?;
            let mut progress = |event: ProgressEvent| match event {
                ProgressEvent::Entry {
                    path,
                    bytes_done,
                    bytes_total,
                } => debug!(entry = %path, bytes_done, bytes_total, "extracting archive entry"),
                other => debug!(?other, "restore progress"),
            };
            snapshot::extract_payload(reader, &dest, &mut progress)
        })
        .await
        .map_err(|e| ArchiveError::Other(format!("archive reader task failed: {e}")))?
    }

    /// Highest applied migration in the *live* database — what this build's
    /// schema actually is, rather than what the binary claims.
    async fn newest_local_migration(&self) -> Result<Option<i64>, ArchiveError> {
        match database_repository::database_newest_migration(&self.database).await {
            Ok(version) => Ok(version),
            Err(e) => {
                // A database with no migration table is a test fixture or a
                // pre-migration install; treating that as "no opinion" is
                // better than blocking a legitimate restore.
                warn!(error = %e, "could not read local migration version; skipping the newer-backup check");
                Ok(None)
            }
        }
    }

    /// Swap the snapshot in, following `BackupAdapter::restore_backup`:
    /// `VACUUM INTO` safety copy (falling back to file copy if closed), close
    /// the database, copy to a temp name, delete stale `-wal`/`-shm` sidecars,
    /// rename, and roll back if the rename fails.
    async fn swap_database(&self, snapshot_path: &Path) -> Result<(), ArchiveError> {
        let safety = self.db_path.with_extension("db.pre_restore");
        // repository-barrier-allow: the live database file is the resource.
        if self.db_path.exists() {
            self.write_safety_copy(&safety).await?;
            info!(path = %safety.display(), "created safety copy of the live database");
        }

        info!("closing database connections before swapping in the restored database");
        self.database.close().await;

        let temp_path = self.db_path.with_extension("db.restoring");
        if let Err(e) = tokio::fs::copy(snapshot_path, &temp_path).await {
            // repository-barrier-allow: rolling back the live database file.
            if safety.exists() && !self.db_path.exists() {
                if let Some(note) = roll_back_database(&safety, &self.db_path).await {
                    return Err(ArchiveError::Other(format!("{e}.{note}")));
                }
            }
            return Err(ArchiveError::Io(e));
        }

        let swapped = match remove_db_wal_sidecars(&self.db_path).await {
            Ok(()) => {
                crate::features::backup::adapter::rename_db_after_close(&temp_path, &self.db_path)
                    .await
            }
            Err(e) => Err(e),
        };

        match swapped {
            Ok(()) => {
                info!("database restored; a restart is required to reconnect");
                Ok(())
            }
            Err(e) => {
                // repository-barrier-allow: rolling back the live database file.
                let note = if safety.exists() {
                    roll_back_database(&safety, &self.db_path).await
                } else {
                    None
                };
                let _ = tokio::fs::remove_file(&temp_path).await;
                match note {
                    Some(note) => Err(ArchiveError::Other(format!("{e}.{note}"))),
                    None => Err(ArchiveError::Io(e)),
                }
            }
        }
    }

    async fn write_safety_copy(&self, destination: &Path) -> Result<(), ArchiveError> {
        if self.database.is_reachable().await {
            let file_name = destination
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("database.db");
            let temp_path =
                destination.with_file_name(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));
            let temp_str = temp_path.to_string_lossy().to_string();
            match self.database.vacuum_into(&temp_str).await {
                Ok(()) => {
                    if let Err(error) = tokio::fs::rename(&temp_path, destination).await {
                        let _ = tokio::fs::remove_file(&temp_path).await;
                        return Err(ArchiveError::Io(error));
                    }
                    return Ok(());
                }
                Err(error) => {
                    let _ = tokio::fs::remove_file(&temp_path).await;
                    if self.database.is_reachable().await {
                        return Err(ArchiveError::Database(format!(
                            "failed to create safety copy of live database: {error}"
                        )));
                    }
                    warn!(%error, "database became unreachable during safety copy; falling back to file copy");
                }
            }
        }

        tokio::fs::copy(&self.db_path, destination).await?;
        Ok(())
    }

    /// Copy `files/<sha>/<name>` into the content-addressed library, skipping
    /// anything already there. Same digest, same bytes — copying again would
    /// only risk clobbering a good file with a partial read.
    async fn merge_files_library(&self, files_dir: Option<&Path>) -> u64 {
        let Some(files_dir) = files_dir else {
            return 0;
        };
        let Some(root) = self.files_root.clone() else {
            warn!("no files library root; skipping file restore");
            return 0;
        };

        let files_dir = files_dir.to_path_buf();
        let restored = tokio::task::spawn_blocking(move || copy_new_files(&files_dir, &root)).await;
        match restored {
            Ok(count) => {
                info!(count, "restored files into the content-addressed library");
                count
            }
            Err(e) => {
                warn!(error = %e, "file library restore task failed");
                0
            }
        }
    }

    /// Copy saved web articles back into the web archive, skipping any file
    /// already there. Each article has its own uniquely named folder, so a
    /// file that exists is the same article and is left as it is.
    async fn merge_web_archive(&self, web_archive_dir: Option<&Path>) -> u64 {
        let Some(web_archive_dir) = web_archive_dir else {
            return 0;
        };
        let Some(root) = self.web_archive_root.clone() else {
            warn!("no web archive root; skipping web article restore");
            return 0;
        };

        let source = web_archive_dir.to_path_buf();
        let restored = tokio::task::spawn_blocking(move || copy_missing_tree(&source, &root)).await;
        match restored {
            Ok(count) => {
                info!(count, "restored saved web articles");
                count
            }
            Err(e) => {
                warn!(error = %e, "web archive restore task failed");
                0
            }
        }
    }

    /// Frozen web page copies go back beside the web archive, never
    /// overwriting a file already there.
    async fn merge_web_snapshots(&self, web_snapshots_dir: Option<&Path>) -> u64 {
        let Some(web_snapshots_dir) = web_snapshots_dir else {
            return 0;
        };
        let Some(root) = self
            .web_archive_root
            .as_deref()
            .and_then(format::web_snapshots_root_beside)
        else {
            warn!("no web archive root; skipping frozen web snapshot restore");
            return 0;
        };
        let source = web_snapshots_dir.to_path_buf();
        match tokio::task::spawn_blocking(move || copy_missing_tree(&source, &root)).await {
            Ok(count) => {
                info!(count, "restored frozen web snapshots");
                count
            }
            Err(e) => {
                warn!(error = %e, "web snapshot restore task failed");
                0
            }
        }
    }

    /// Chat pictures go back beside the web archive the same way, never
    /// overwriting a file already there.
    async fn merge_chat_images(&self, chat_images_dir: Option<&Path>) -> u64 {
        let Some(chat_images_dir) = chat_images_dir else {
            return 0;
        };
        let Some(root) = self
            .web_archive_root
            .as_deref()
            .and_then(format::chat_images_root_beside)
        else {
            warn!("no web archive root; skipping chat image restore");
            return 0;
        };
        let source = chat_images_dir.to_path_buf();
        match tokio::task::spawn_blocking(move || copy_missing_tree(&source, &root)).await {
            Ok(count) => {
                info!(count, "restored chat images");
                count
            }
            Err(e) => {
                warn!(error = %e, "chat image restore task failed");
                0
            }
        }
    }

    /// Put the vault back where it belongs when that is unambiguous, and
    /// beside it when it is not. Overwriting a vault the user has been
    /// editing would be the one unrecoverable mistake this feature could make.
    async fn restore_vault(
        &self,
        vault_dir: Option<&Path>,
    ) -> Result<Option<PathBuf>, ArchiveError> {
        let Some(vault_dir) = vault_dir else {
            return Ok(None);
        };

        let settings = self
            .settings_repo
            .get_all()
            .await
            .map_err(|e| ArchiveError::Other(format!("could not read settings: {e}")))?;
        let Some(target) =
            lattice_core::shared::fs::roots::resolve_vault_root(&settings.vault.vault_path)
        else {
            warn!("no vault path could be resolved; leaving the restored vault unplaced");
            return Ok(None);
        };

        let source = vault_dir.to_path_buf();
        let destination = target.clone();
        let placed = tokio::task::spawn_blocking(move || place_vault(&source, &destination))
            .await
            .map_err(|e| ArchiveError::Other(format!("vault restore task failed: {e}")))??;

        if placed == target {
            info!(path = %placed.display(), "vault restored in place");
            Ok(None)
        } else {
            warn!(
                path = %placed.display(),
                "existing vault was not empty; restored copy written beside it"
            );
            Ok(Some(placed))
        }
    }

    /// Only when this machine has none. A restored `settings.json` carries
    /// the *old* machine's model paths and indexed folders, which would be
    /// wrong here — but an empty install has nothing better.
    async fn restore_settings_file(&self, settings_file: Option<&Path>) {
        let Some(settings_file) = settings_file else {
            return;
        };
        let target = self.app_data_dir.join("settings.json");
        // repository-barrier-allow: settings.json is the file resource itself.
        if target.exists() {
            debug!("settings.json already exists; the archived copy was not restored");
            return;
        }
        match tokio::fs::copy(settings_file, &target).await {
            Ok(_) => info!(path = %target.display(), "restored settings.json"),
            Err(e) => warn!(error = %e, "could not restore settings.json"),
        }
    }

    /// Embeddings and clusters were stripped from the snapshot;
    /// the app has to rebuild them. The marker survives the restart that the
    /// database swap requires, which an in-memory flag would not.
    async fn mark_reembed_required(&self) {
        let marker = self.app_data_dir.join(REEMBED_MARKER);
        let body = chrono::Utc::now().to_rfc3339();
        match write_marker_atomic(&marker, body.as_bytes()).await {
            Ok(()) => info!(path = %marker.display(), "flagged the corpus for re-embedding"),
            Err(e) => warn!(error = %e, "could not write the re-embed marker"),
        }
    }

    /// Tell startup `library_owner` reconciliation that this database was just
    /// restored from a snapshot whose `library_owner` table was excluded, so an
    /// existing host `owner` file should be adopted rather than treated as
    /// belonging to a separate install.
    async fn mark_owner_restore_pending(&self) {
        let Some(marker) = format::owner_restore_marker_beside(
            self.files_root.as_deref(),
            self.web_archive_root.as_deref(),
        ) else {
            debug!("no lattice home root; skipping owner.restore marker");
            return;
        };
        let body = chrono::Utc::now().to_rfc3339();
        match write_marker_atomic(&marker, body.as_bytes()).await {
            Ok(()) => {
                debug!(path = %marker.display(), "marked library_owner for post-restore adoption")
            }
            Err(e) => warn!(error = %e, "could not write owner.restore marker"),
        }
    }

    /// After a secret-based restore, keep the key and ensure `archive-config.json`
    /// carries the matching envelope so scheduled backups and passphrase rotations
    /// never hit a permanent KCV mismatch.
    async fn adopt_key(
        &self,
        master: &MasterKey,
        envelope: &format::KeyEnvelope,
    ) -> Result<(), ArchiveError> {
        let existing_config = ArchiveConfig::load(&self.app_data_dir).await?;
        let next_config = match existing_config.clone() {
            Some(mut config) => {
                config.envelope = envelope.clone();
                config
            }
            None => ArchiveConfig {
                envelope: envelope.clone(),
                // The source machine's destination folder does not exist here.
                destination: None,
                ..ArchiveConfig::default()
            },
        };

        // Atomically persist the matching envelope BEFORE replacing the key in
        // `key_store`, and roll back `archive-config.json` if storing the key
        // fails, so the stored key and config envelope never diverge.
        next_config.save(&self.app_data_dir).await?;
        if let Err(err) = self.key_store.store(master) {
            match existing_config {
                Some(prev) => {
                    if let Err(rb_err) = prev.save(&self.app_data_dir).await {
                        warn!(
                            error = %rb_err,
                            "could not roll back archive-config.json after key store failure"
                        );
                    }
                }
                None => {
                    let _ = tokio::fs::remove_file(ArchiveConfig::path(&self.app_data_dir)).await;
                }
            }
            return Err(err);
        }

        info!("adopted the backup key from the restored archive");
        Ok(())
    }
}

/// Writes a restore marker atomically via a unique temp file + `sync_all` +
/// rename so a crash mid-write cannot leave an empty or torn marker file.
async fn write_marker_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;

    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "marker path has no parent directory",
        )
    })?;
    tokio::fs::create_dir_all(parent).await?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "marker".to_string());
    let tmp_path = parent.join(format!(".{file_name}.{}.tmp", uuid::Uuid::new_v4()));

    let write_res: std::io::Result<()> = async {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let mut file = options.open(&tmp_path).await?;
        file.write_all(bytes).await?;
        file.sync_all().await?;
        Ok(())
    }
    .await;

    if let Err(err) = write_res {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }

    if let Err(err) = tokio::fs::rename(&tmp_path, path).await {
        let _ = tokio::fs::remove_file(&tmp_path).await;
        return Err(err);
    }
    #[cfg(unix)]
    if let Ok(dir) = tokio::fs::File::open(parent).await {
        let _ = dir.sync_all().await;
    }
    Ok(())
}

/// `placeholder::wait_for_hydration` takes a `&mut dyn FnMut` progress sink,
/// which makes the future it returns neither `Send` nor `Sync` — and a Tauri
/// command's future must be `Send`. Give it a thread and a runtime of its own
/// so the non-`Send` borrow never has to cross a thread boundary, and so the
/// wait cannot deadlock a single-threaded caller.
///
/// This runs at most once per restore, and only for a file a sync client has
/// evicted, so the extra runtime costs nothing that matters.
async fn wait_for_hydration_off_thread(source: &Path) -> Result<(), ArchiveError> {
    let source = source.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .map_err(ArchiveError::Io)?;
        let result = runtime.block_on(async {
            let mut progress = |elapsed: Duration| {
                debug!(
                    seconds = elapsed.as_secs(),
                    "waiting for the sync client to download the backup"
                );
            };
            placeholder::wait_for_hydration(&source, HYDRATION_TIMEOUT, &mut progress).await
        });
        // `placeholder::spawn_hydration_nudge` detaches a blocking `File::read`
        // on the OS File Provider / CldFlt driver that may remain blocked after
        // timeout. Shut down the runtime in the background so timeout returns
        // promptly instead of hanging forever in `Runtime::drop`.
        runtime.shutdown_background();
        result
    })
    .await
    .map_err(|e| ArchiveError::Other(format!("hydration wait task failed: {e}")))?
}

fn read_header_from(source: &Path) -> Result<(format::ArchiveHeader, Vec<u8>), ArchiveError> {
    let mut file = std::fs::File::open(source)?;
    format::read_header(&mut file)
}

#[cfg(test)]
mod tests;
