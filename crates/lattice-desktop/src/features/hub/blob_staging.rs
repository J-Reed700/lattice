//! Streaming staged blob store (`data_dir/hub_staging/{client_key}/{sha256}`)
//! with SHA-256 verification, atomic disk-quota enforcement, RAII `.part`
//! cleanup, and 24h TTL/orphan sweep.

use crate::features::hub::repository::staging_store;
use async_trait::async_trait;
use chrono::Utc;
use lattice_core::shared::persistence::Database;
use lattice_hub::domain::{
    BlobPresence, ClientId, ContentDigest, HubError, HubResult, StagedBlob, DEFAULT_MAX_BLOB_BYTES,
    DEFAULT_STAGING_QUOTA_BYTES,
};
use lattice_hub::policy::WriteScope;
use lattice_hub::ports::{
    BlobStaging, BlobStream, BLOB_STREAM_BUFFER_BYTES, DEFAULT_STAGING_TTL_SECS,
};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

/// Prune idle entries from internal per-client/per-key maps once they grow past
/// this threshold (cache compaction threshold, not a client or upload cap).
const STATE_MAP_PRUNE_THRESHOLD: usize = 256;

/// Interval between background staging TTL sweeps.
const SWEEP_INTERVAL: Duration = Duration::from_secs(3_600);

/// Subdirectory inside `data_dir` holding staged spoke uploads.
pub const STAGING_DIR_NAME: &str = "hub_staging";

/// Bounds and storage location for [`FsBlobStaging`].
#[derive(Debug, Clone)]
pub struct BlobStagingConfig {
    /// Directory where per-client staged blobs and in-flight `.part` files live.
    pub staging_dir: PathBuf,
    /// Maximum size of a single staged blob upload (disk-exhaustion guard).
    pub max_blob_bytes: u64,
    /// Maximum total bytes across committed staged blobs and in-flight uploads.
    pub staging_quota_bytes: u64,
    /// Age after which unclaimed staged blobs, orphans, and stale `.part` files are swept.
    pub ttl: Duration,
}

impl BlobStagingConfig {
    /// Default configuration rooted at `data_dir/hub_staging`.
    pub fn for_data_dir(data_dir: &Path) -> Self {
        Self {
            staging_dir: data_dir.join(STAGING_DIR_NAME),
            max_blob_bytes: DEFAULT_MAX_BLOB_BYTES,
            staging_quota_bytes: DEFAULT_STAGING_QUOTA_BYTES,
            ttl: Duration::from_secs(DEFAULT_STAGING_TTL_SECS),
        }
    }
}

/// Summary returned by [`sweep_expired_staged_blobs`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SweepReport {
    pub removed_blobs: usize,
    pub removed_parts: usize,
}

type ClientInFlightMap = parking_lot::Mutex<HashMap<String, Arc<AtomicU64>>>;
type CommitLock = Arc<tokio::sync::Mutex<()>>;
type CommitLockMap = parking_lot::Mutex<HashMap<(String, String), CommitLock>>;

/// Filesystem + SQLite implementation of [`BlobStaging`].
#[derive(Clone)]
pub struct FsBlobStaging {
    database: Database,
    config: BlobStagingConfig,
    /// Per-client bytes currently written by in-flight `PUT` streams (not yet
    /// in SQLite) so one client's large upload cannot trigger `QuotaExceeded`
    /// for unrelated clients. Authoritative quota enforcement is re-checked
    /// atomically inside `upsert_staged_blob`.
    in_flight_bytes: Arc<ClientInFlightMap>,
    /// Serializes final rename + SQLite upsert + rollback per `(client, sha256)`
    /// so concurrent uploads of the same digest cannot unlink a committed blob.
    commit_locks: Arc<CommitLockMap>,
}

impl FsBlobStaging {
    pub fn new(database: Database, config: BlobStagingConfig) -> Self {
        Self {
            database,
            config,
            in_flight_bytes: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            commit_locks: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        }
    }

    fn client_in_flight_counter(&self, client: &ClientId) -> Arc<AtomicU64> {
        let mut map = self.in_flight_bytes.lock();
        if map.len() > STATE_MAP_PRUNE_THRESHOLD {
            map.retain(|_, counter| {
                Arc::strong_count(counter) > 1 || counter.load(Ordering::Acquire) > 0
            });
        }
        Arc::clone(
            map.entry(client.as_str().to_owned())
                .or_insert_with(|| Arc::new(AtomicU64::new(0))),
        )
    }

    fn commit_lock(&self, client: &ClientId, hex: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.commit_locks.lock();
        if locks.len() > STATE_MAP_PRUNE_THRESHOLD {
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        Arc::clone(
            locks
                .entry((client.as_str().to_owned(), hex.to_owned()))
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    pub fn config(&self) -> &BlobStagingConfig {
        &self.config
    }

    pub fn staging_dir(&self) -> &Path {
        &self.config.staging_dir
    }

    /// Returns the per-client staging directory (`hub_staging/{sha256(client_id)}`).
    pub fn client_dir(&self, client: &ClientId) -> PathBuf {
        self.config
            .staging_dir
            .join(staging_store::client_staging_key(client.as_str()))
    }

    /// Returns the path of a staged blob owned by `client`.
    pub fn staged_path(&self, client: &ClientId, sha256_hex: &str) -> PathBuf {
        self.client_dir(client).join(sha256_hex)
    }

    /// Removes expired staged blobs, orphan files, and stale `.part` files now.
    pub async fn sweep_expired(&self) -> HubResult<SweepReport> {
        sweep_expired_staged_blobs(&self.database, &self.config.staging_dir, self.config.ttl).await
    }

    /// Spawns hourly sweeps until `shutdown` fires.
    pub fn spawn_sweep_loop(&self, shutdown: CancellationToken) -> tokio::task::JoinHandle<()> {
        let staging = self.clone();
        // raw-spawn: periodic staging TTL sweep cancelled cleanly by `HubHandle::shutdown`
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(SWEEP_INTERVAL);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    () = shutdown.cancelled() => break,
                    _ = interval.tick() => {
                        match staging.sweep_expired().await {
                            Ok(report) if report.removed_blobs > 0 || report.removed_parts > 0 => {
                                tracing::info!(
                                    removed_blobs = report.removed_blobs,
                                    removed_parts = report.removed_parts,
                                    "Swept expired hub staged blobs"
                                );
                            }
                            Ok(_) => {}
                            Err(err) => {
                                tracing::warn!(error = %err, "Hub staging TTL sweep failed");
                            }
                        }
                    }
                }
            }
        })
    }
}

#[async_trait]
impl BlobStaging for FsBlobStaging {
    async fn exists_for_scope(
        &self,
        sha256: &ContentDigest,
        client: &ClientId,
        scope: &WriteScope,
    ) -> HubResult<BlobPresence> {
        let hex = sha256.to_hex();
        if let Some(size_bytes) =
            staging_store::staged_blob_size(&self.database, &hex, client).await?
        {
            if tokio::fs::metadata(self.staged_path(client, &hex))
                .await
                .is_ok_and(|meta| meta.is_file())
            {
                return Ok(BlobPresence::Present { size_bytes });
            }
        }
        match staging_store::find_doc_blob_in_write_vaults(&self.database, &hex, scope).await? {
            Some(size_bytes) => Ok(BlobPresence::Present { size_bytes }),
            None => Ok(BlobPresence::Missing),
        }
    }

    async fn stage(
        &self,
        sha256: &ContentDigest,
        client: &ClientId,
        mut stream: BlobStream,
    ) -> HubResult<StagedBlob> {
        let hex = sha256.to_hex();
        let client_dir = self.client_dir(client);
        tokio::fs::create_dir_all(&client_dir)
            .await
            .map_err(|err| {
                HubError::Internal(format!("failed to create hub staging dir: {err}"))
            })?;

        let committed_bytes =
            staging_store::total_staged_bytes_excluding(&self.database, client, &hex).await?;
        let part_path = client_dir.join(format!("{hex}.{}.part", Uuid::new_v4()));
        let mut part_guard = TempPartGuard::new(part_path.clone());
        let mut quota_guard = InFlightReservation::new(self.client_in_flight_counter(client));

        let mut file = tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part_path)
            .await
            .map_err(|err| HubError::Internal(format!("failed to create temp part file: {err}")))?;

        let mut hasher = Sha256::new();
        // Heap buffer sized to the documented 64 KiB streaming chunk bound so
        // async state machines stay small on the stack.
        let mut buf = vec![0u8; BLOB_STREAM_BUFFER_BYTES];
        let mut written: u64 = 0;

        loop {
            let read_len = stream.read(&mut buf).await.map_err(|err| {
                HubError::Internal(format!("failed to read upload stream: {err}"))
            })?;
            if read_len == 0 {
                break;
            }

            let chunk_len = u64::try_from(read_len)
                .map_err(|_| HubError::Internal("chunk length overflows u64".into()))?;
            let next_written = written.saturating_add(chunk_len);
            if next_written > self.config.max_blob_bytes {
                return Err(HubError::PayloadTooLarge {
                    max_bytes: self.config.max_blob_bytes,
                });
            }

            if !quota_guard.try_reserve(chunk_len, committed_bytes, self.config.staging_quota_bytes)
            {
                return Err(HubError::QuotaExceeded);
            }

            let Some(chunk) = buf.get(..read_len) else {
                return Err(HubError::Internal("read length exceeded buffer".into()));
            };
            hasher.update(chunk);
            file.write_all(chunk).await.map_err(|err| {
                HubError::Internal(format!("failed to write temp part file: {err}"))
            })?;
            written = next_written;
        }

        let computed_bytes: [u8; 32] = hasher.finalize().into();
        if computed_bytes != *sha256.as_bytes() {
            return Err(HubError::DigestMismatch);
        }

        file.sync_all()
            .await
            .map_err(|err| HubError::Internal(format!("failed to fsync temp part file: {err}")))?;
        drop(file);

        let final_path = self.staged_path(client, &hex);
        let commit_lock = self.commit_lock(client, &hex);
        let _commit_guard = commit_lock.lock().await;
        let existed_before = tokio::fs::try_exists(&final_path).await.map_err(|err| {
            HubError::Internal(format!("failed to check staged blob path: {err}"))
        })?;
        tokio::fs::rename(&part_path, &final_path)
            .await
            .map_err(|err| HubError::Internal(format!("failed to commit staged blob: {err}")))?;
        part_guard.disarm();

        // Re-check quota atomically inside SQLite write tx. If recording fails
        // for a brand-new blob, remove the newly renamed file only when no
        // committed SQLite row owns `(client, hex)`.
        let already_staged = match staging_store::upsert_staged_blob(
            &self.database,
            &hex,
            written,
            client,
            self.config.staging_quota_bytes,
        )
        .await
        {
            Ok(already) => already,
            Err(err) => {
                if !existed_before
                    && matches!(
                        staging_store::staged_blob_size(&self.database, &hex, client).await,
                        Ok(None)
                    )
                {
                    let _ = tokio::fs::remove_file(&final_path).await;
                }
                return Err(err);
            }
        };

        Ok(StagedBlob {
            sha256: *sha256,
            size_bytes: written,
            already_staged,
        })
    }
}

/// Deletes unclaimed staged blobs older than `ttl`, orphan non-`.part` files
/// lacking a DB row (after the `ttl` grace window), and stale `.part` files
/// left by interrupted processes. Never touches `ContentAddressedStorage`.
pub async fn sweep_expired_staged_blobs(
    db: &Database,
    staging_dir: &Path,
    ttl: Duration,
) -> HubResult<SweepReport> {
    let chrono_ttl =
        chrono::Duration::from_std(ttl).unwrap_or_else(|_| chrono::Duration::hours(24));
    let cutoff = (Utc::now() - chrono_ttl).to_rfc3339();
    let expired_entries = staging_store::delete_expired_staged_blobs(db, &cutoff).await?;

    let mut report = SweepReport::default();
    for (client_id, hash) in expired_entries {
        let path = staging_dir
            .join(staging_store::client_staging_key(&client_id))
            .join(&hash);
        match tokio::fs::remove_file(&path).await {
            Ok(()) => report.removed_blobs += 1,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(path = %path.display(), error = %err, "Failed to unlink expired staged blob");
            }
        }
    }

    let live_keys = staging_store::live_staged_keys(db).await?;
    let mut entries = match tokio::fs::read_dir(staging_dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(err) => {
            return Err(HubError::Internal(format!(
                "failed to read staging dir during sweep: {err}"
            )));
        }
    };

    let now = SystemTime::now();
    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|err| HubError::Internal(format!("failed to scan staging dir: {err}")))?
    {
        let path = entry.path();
        let Ok(file_type) = entry.file_type().await else {
            continue;
        };
        if file_type.is_dir() {
            let client_key = entry.file_name().to_string_lossy().into_owned();
            sweep_client_dir(&path, &client_key, &live_keys, ttl, now, &mut report).await?;
            // Best-effort cleanup of empty per-client directories.
            let _ = tokio::fs::remove_dir(&path).await;
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("part") {
            continue;
        }
        if file_age_ge(&entry, now, ttl).await {
            unlink_part(&path, &mut report).await;
        }
    }

    Ok(report)
}

async fn sweep_client_dir(
    client_dir: &Path,
    client_key: &str,
    live_keys: &std::collections::HashSet<(String, String)>,
    ttl: Duration,
    now: SystemTime,
    report: &mut SweepReport,
) -> HubResult<()> {
    let mut entries = match tokio::fs::read_dir(client_dir).await {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => {
            return Err(HubError::Internal(format!(
                "failed to read client staging dir during sweep: {err}"
            )));
        }
    };

    while let Some(entry) = entries
        .next_entry()
        .await
        .map_err(|err| HubError::Internal(format!("failed to scan client staging dir: {err}")))?
    {
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) == Some("part") {
            if file_age_ge(&entry, now, ttl).await {
                unlink_part(&path, report).await;
            }
            continue;
        }

        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !live_keys.contains(&(client_key.to_owned(), file_name))
            && file_age_ge(&entry, now, ttl).await
        {
            match tokio::fs::remove_file(&path).await {
                Ok(()) => report.removed_blobs += 1,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    tracing::warn!(path = %path.display(), error = %err, "Failed to unlink orphan staged blob");
                }
            }
        }
    }
    Ok(())
}

async fn file_age_ge(entry: &tokio::fs::DirEntry, now: SystemTime, ttl: Duration) -> bool {
    let Ok(metadata) = entry.metadata().await else {
        return false;
    };
    let Ok(modified) = metadata.modified() else {
        return false;
    };
    now.duration_since(modified).unwrap_or(Duration::ZERO) >= ttl
}

async fn unlink_part(path: &Path, report: &mut SweepReport) {
    match tokio::fs::remove_file(path).await {
        Ok(()) => report.removed_parts += 1,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            tracing::warn!(path = %path.display(), error = %err, "Failed to unlink stale part file");
        }
    }
}

/// Removes an uncommitted `.part` file on error, digest mismatch, or cancel.
struct TempPartGuard {
    path: PathBuf,
    armed: bool,
}

impl TempPartGuard {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for TempPartGuard {
    fn drop(&mut self) {
        if self.armed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Tracks bytes reserved by one in-flight upload and releases them on drop.
struct InFlightReservation {
    counter: Arc<AtomicU64>,
    reserved: u64,
}

impl InFlightReservation {
    fn new(counter: Arc<AtomicU64>) -> Self {
        Self {
            counter,
            reserved: 0,
        }
    }

    fn try_reserve(&mut self, bytes: u64, committed_bytes: u64, quota: u64) -> bool {
        let mut current = self.counter.load(Ordering::Relaxed);
        loop {
            let projected = committed_bytes
                .saturating_add(current)
                .saturating_add(bytes);
            if projected > quota {
                return false;
            }
            let next = current.saturating_add(bytes);
            match self.counter.compare_exchange_weak(
                current,
                next,
                Ordering::AcqRel,
                Ordering::Relaxed,
            ) {
                Ok(_) => {
                    self.reserved = self.reserved.saturating_add(bytes);
                    return true;
                }
                Err(observed) => current = observed,
            }
        }
    }
}

impl Drop for InFlightReservation {
    fn drop(&mut self) {
        if self.reserved > 0 {
            self.counter.fetch_sub(self.reserved, Ordering::AcqRel);
        }
    }
}
