//! Content-addressed file storage for the library.
//!
//! Stores immutable copies at `~/.lattice/files/{sha256_hash}/original_filename.ext`,
//! deduplicates by SHA-256 content hash, preserves original filenames for UX,
//! and owns deletion of those copies.
//!
//! # Concurrency
//!
//! Every mutation of a blob happens under a lock keyed by that blob's hash, so
//! an import and a delete of the same content serialize. An import additionally
//! takes a `BlobLease` before it copies and holds it past that lock, which is
//! what stops a delete arriving *after* the copy but *before* the document row
//! commits from removing a blob that is about to be referenced.

use crate::infrastructure::file_system::compute_file_sha256_async;
use async_trait::async_trait;
use lattice_core::application::ports::content_addressed_storage_port::{
    is_blob_hash, BlobLeases, BlobReferenceCheck, BlobRemoval, ContentAddressedStoragePort,
    ImportedBlob, RetainReason,
};
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::fs::owned_folder::OwnedFolder;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs;

#[path = "cas_staging.rs"]
mod cas_staging;

/// Drop unheld per-hash locks above this count after sweeps.
const LOCK_CACHE_HIGH_WATER: usize = 256;

/// Age before orphaned `.tmp-*` CAS staging files are swept (1h exceeds max
/// local copy duration on slow/network disks while reclaiming crash debris).
pub use lattice_core::application::ports::content_addressed_storage_port::STALE_CAS_TMP_AGE;

/// Content-addressed file storage implementation.
///
/// Stores files in `~/.lattice/files/{hash}/filename` layout.
///
/// # Thread Safety
///
/// All operations are async and use Tokio's thread-safe file I/O. Mutations of
/// one blob are serialized by a per-hash async lock.
///
/// # Deduplication
///
/// Files with identical content (same SHA256) are stored only once.
/// Subsequent imports return the existing library path.
pub struct ContentAddressedStorage {
    /// Root directory for library storage (~/.lattice/files/)
    library_root: PathBuf,
    owned: OwnedFolder,
    /// Imports currently in flight, by hash.
    leases: Arc<BlobLeases>,
    /// Per-hash mutual exclusion for copy and remove.
    locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
}

impl ContentAddressedStorage {
    /// Create a new content-addressed storage instance.
    ///
    /// Uses default library root: `~/.lattice/files/`
    ///
    /// # Errors
    ///
    /// - `AppError::InvalidState` if home directory cannot be determined
    pub fn new() -> Result<Self> {
        let library_root = Self::default_library_root()?;
        Ok(Self::with_root(library_root))
    }

    /// Create storage with custom library root.
    pub fn with_root(library_root: PathBuf) -> Self {
        Self {
            owned: OwnedFolder::new(&library_root),
            library_root,
            leases: BlobLeases::new(),
            locks: Mutex::new(HashMap::new()),
        }
    }

    /// Get default library root directory.
    ///
    /// Returns `~/.lattice/files/`
    ///
    /// # Errors
    ///
    /// - `AppError::InvalidState` if home directory cannot be determined
    pub(crate) fn default_library_root() -> Result<PathBuf> {
        lattice_core::shared::fs::roots::library_root()
    }

    /// Removes orphaned `.tmp-*` staging files in `library_root` left behind by
    /// interrupted copies older than `max_age` (default 1 hour in `LibraryGc`,
    /// guarding active in-flight copies from premature deletion).
    pub async fn sweep_stale_tmp_files(&self, max_age: std::time::Duration) -> Result<usize> {
        let mut entries = match fs::read_dir(&self.library_root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(error) => {
                return Err(AppError::FileStorage(format!(
                    "Failed to list library root for tmp sweep: {error}"
                )))
            }
        };
        let now = std::time::SystemTime::now();
        let mut removed = 0usize;
        while let Some(entry) = entries
            .next_entry()
            .await
            .map_err(|error| AppError::FileStorage(format!("Failed to read entry: {error}")))?
        {
            let name = entry.file_name();
            if !name.to_string_lossy().starts_with(".tmp-") {
                continue;
            }
            let Ok(metadata) = entry.metadata().await else {
                continue;
            };
            if !metadata.is_file() {
                continue;
            }
            let is_stale = metadata
                .modified()
                .ok()
                .and_then(|mtime| now.duration_since(mtime).ok())
                .is_some_and(|age| age >= max_age);
            if !is_stale {
                continue;
            }
            match fs::remove_file(entry.path()).await {
                Ok(()) => removed += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    tracing::warn!(
                        path = %entry.path().display(),
                        %error,
                        "Failed to remove stale CAS temp file"
                    );
                }
            }
        }
        Ok(removed)
    }

    /// The lock guarding mutations of one blob.
    fn hash_lock(&self, hash: &str) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = self.locks.lock();
        if locks.len() > LOCK_CACHE_HIGH_WATER {
            // A strong count of 1 means this map holds the only handle, so no
            // task is inside — or waiting for — that lock.
            locks.retain(|_, lock| Arc::strong_count(lock) > 1);
        }
        Arc::clone(
            locks
                .entry(hash.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(()))),
        )
    }

    /// Compute SHA256 hash of file content.
    ///
    /// # Errors
    ///
    /// - `AppError::FileNotFound` if file doesn't exist
    /// - `AppError::FileRead` if cannot read file
    async fn compute_file_hash(&self, path: &Path) -> Result<String> {
        compute_file_sha256_async(path).await
    }

    /// Get directory path for a hash.
    ///
    /// Only ever called with a hash that passed `is_blob_hash`, which is what
    /// keeps `{hash}` a single, inert directory name.
    fn hash_directory(&self, hash: &str) -> PathBuf {
        self.library_root.join(hash)
    }

    /// Extract filename from path.
    ///
    /// # Errors
    ///
    /// - `AppError::InvalidInput` if path has no filename component
    fn extract_filename(path: &Path) -> Result<String> {
        path.file_name()
            .and_then(|n| n.to_str())
            .map(|s| s.to_string())
            .ok_or_else(|| {
                AppError::InvalidInput(format!("Path has no filename: {}", path.display()))
            })
    }

    /// Place the source file's content under `{root}/{hash}/{filename}`, or
    /// return the copy that is already there, and whether this call copied it.
    /// The caller holds the per-hash lock.
    async fn place_in_library_named(
        &self,
        source_path: &Path,
        hash: &str,
        filename: &str,
    ) -> Result<(PathBuf, bool)> {
        let hash_dir = self.hash_directory(hash);
        let library_path = Self::safe_blob_path(&hash_dir, filename)?;

        if hash_dir.exists() {
            if library_path.exists() {
                tracing::info!(
                    %hash,
                    path = %library_path.display(),
                    "File already in library (duplicate detected by hash)"
                );
                return Ok((library_path, false));
            }

            // Same content under a different filename is still a duplicate.
            let mut entries = fs::read_dir(&hash_dir).await.map_err(|e| {
                AppError::FileStorage(format!("Failed to read hash directory: {}", e))
            })?;

            if let Some(entry) = entries.next_entry().await.map_err(|e| {
                AppError::FileStorage(format!("Failed to read directory entry: {}", e))
            })? {
                let existing_path = entry.path();
                tracing::info!(
                    %hash,
                    existing = %existing_path.display(),
                    source = %source_path.display(),
                    "Duplicate content detected (different filename)"
                );
                return Ok((existing_path, false));
            }

            // Directory exists but is empty — fall through and copy.
        }

        let hash_dir_existed = hash_dir.exists();
        let tmp_path = self
            .library_root
            .join(format!(".tmp-{hash}-{}", uuid::Uuid::new_v4()));
        let mut staging_guard = cas_staging::StagingGuard::new(
            tmp_path.clone(),
            (!hash_dir_existed).then(|| hash_dir.clone()),
        );
        fs::create_dir_all(&hash_dir).await.map_err(|e| {
            AppError::FileStorage(format!("Failed to create hash directory: {}", e))
        })?;

        // Copy to a unique staging file, then atomically rename it into place.
        // `fs::copy` clones instantly on APFS and keeps the source's privacy
        // bits, but also a read-only bit, which must go before the fsync open.
        let copy_result = async {
            fs::copy(source_path, &tmp_path).await.map_err(|e| {
                AppError::FileStorage(format!("Failed to copy file to library staging: {e}"))
            })?;
            cas_staging::make_owner_writable(&tmp_path)
                .await
                .map_err(|e| {
                    AppError::FileStorage(format!("Failed to make staged file writable: {e}"))
                })?;
            // Windows' `FlushFileBuffers` needs a handle opened for writing.
            let staged = fs::OpenOptions::new()
                .write(true)
                .open(&tmp_path)
                .await
                .map_err(|e| {
                    AppError::FileStorage(format!("Failed to open staged library file: {e}"))
                })?;
            staged.sync_all().await.map_err(|e| {
                AppError::FileStorage(format!("Failed to fsync staged library file: {e}"))
            })?;
            drop(staged);
            fs::rename(&tmp_path, &library_path).await.map_err(|e| {
                AppError::FileStorage(format!("Failed to commit staged library file: {e}"))
            })
        }
        .await;

        match copy_result {
            Ok(()) => staging_guard.disarm(),
            Err(err) => {
                staging_guard.cleanup_async().await;
                return Err(err);
            }
        }

        tracing::info!(
            %hash,
            source = %source_path.display(),
            library = %library_path.display(),
            "File imported to library"
        );

        Ok((library_path, true))
    }

    async fn place_in_library(&self, source_path: &Path, hash: &str) -> Result<(PathBuf, bool)> {
        let raw_filename = Self::extract_filename(source_path)?;
        let filename = if Self::is_safe_single_segment_filename(&raw_filename) {
            raw_filename
        } else {
            Self::sanitize_local_filename(&raw_filename, hash)
        };
        self.place_in_library_named(source_path, hash, &filename)
            .await
    }

    fn safe_blob_path(hash_dir: &Path, filename: &str) -> Result<PathBuf> {
        if !Self::is_safe_single_segment_filename(filename) {
            return Err(AppError::InvalidInput(format!(
                "Invalid single-segment filename for CAS adoption: {filename:?}"
            )));
        }
        let library_path = hash_dir.join(filename);
        if library_path.parent() != Some(hash_dir) {
            return Err(AppError::InvalidInput(format!(
                "CAS filename escaped hash directory: {filename:?}"
            )));
        }
        Ok(library_path)
    }

    fn sanitize_local_filename(raw: &str, hash: &str) -> String {
        let cleaned: String = raw
            .trim()
            .chars()
            .map(|ch| {
                if matches!(ch, '/' | '\\' | ':' | '<' | '>' | '"' | '|' | '?' | '*')
                    || ch.is_control()
                {
                    '_'
                } else {
                    ch
                }
            })
            .collect();
        let cleaned = cleaned
            .trim_end_matches(|ch: char| ch == '.' || ch.is_whitespace())
            .trim_start();
        if Self::is_safe_single_segment_filename(cleaned) {
            cleaned.to_owned()
        } else {
            format!("{hash}.bin")
        }
    }

    fn is_windows_reserved_device_name(filename: &str) -> bool {
        let stem = match filename.split_once('.') {
            Some((before_dot, _)) => before_dot,
            None => filename,
        }
        .trim_end();
        const RESERVED: &[&str] = &[
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
        ];
        RESERVED
            .iter()
            .any(|reserved| stem.eq_ignore_ascii_case(reserved))
    }

    fn is_safe_single_segment_filename(filename: &str) -> bool {
        if filename.is_empty()
            || filename.trim() != filename
            || filename == "."
            || filename == ".."
            || filename.ends_with('.')
            || filename.len() > 255
            || filename.contains(['/', '\\', ':', '<', '>', '"', '|', '?', '*'])
            || filename.chars().any(char::is_control)
            || Self::is_windows_reserved_device_name(filename)
        {
            return false;
        }
        let mut components = Path::new(filename).components();
        matches!(
            (components.next(), components.next()),
            (Some(std::path::Component::Normal(_)), None)
        )
    }

    /// Total size of every file under `dir`.
    ///
    /// `Ok(None)` when the directory itself does not exist.
    async fn directory_size(dir: &Path) -> Result<Option<u64>> {
        let mut pending = vec![dir.to_path_buf()];
        let mut total = 0_u64;
        let mut read_the_root = false;

        while let Some(current) = pending.pop() {
            let mut entries = match fs::read_dir(&current).await {
                Ok(entries) => entries,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    if read_the_root {
                        // Raced with something removing a subdirectory.
                        continue;
                    }
                    return Ok(None);
                }
                Err(error) => {
                    return Err(AppError::FileStorage(format!(
                        "Failed to read {}: {error}",
                        current.display()
                    )))
                }
            };
            read_the_root = true;

            while let Some(entry) = entries.next_entry().await.map_err(|error| {
                AppError::FileStorage(format!("Failed to read directory entry: {error}"))
            })? {
                match entry.metadata().await {
                    Ok(metadata) if metadata.is_dir() => pending.push(entry.path()),
                    Ok(metadata) => total = total.saturating_add(metadata.len()),
                    Err(error) => tracing::debug!(
                        path = %entry.path().display(),
                        %error,
                        "Could not size a library entry; counting it as zero"
                    ),
                }
            }
        }

        Ok(Some(total))
    }
}

#[async_trait]
impl ContentAddressedStoragePort for ContentAddressedStorage {
    async fn import_file(&self, source_path: &Path) -> Result<ImportedBlob> {
        let hash = self.compute_file_hash(source_path).await?;
        if !is_blob_hash(&hash) {
            return Err(AppError::InvalidState(format!(
                "Computed content hash is not a SHA-256 digest: {hash}"
            )));
        }

        let lock = self.hash_lock(&hash);
        let _guard = lock.lock().await;
        // Taken before the copy and handed to the caller: the blob is
        // protected from the moment it exists until the row referencing it has
        // committed and the caller drops the lease.
        let lease = self.leases.acquire(&hash);
        let (path, created) = self.place_in_library(source_path, &hash).await?;

        Ok(ImportedBlob {
            path,
            hash,
            lease,
            created,
        })
    }

    async fn import_file_named(
        &self,
        source_path: &Path,
        expected_hash: &str,
        filename: &str,
    ) -> Result<ImportedBlob> {
        if !is_blob_hash(expected_hash) {
            return Err(AppError::InvalidInput(format!(
                "Invalid SHA-256 blob hash: {expected_hash}"
            )));
        }
        if !Self::is_safe_single_segment_filename(filename) {
            return Err(AppError::InvalidInput(format!(
                "Invalid single-segment filename for CAS adoption: {filename:?}"
            )));
        }
        let actual_hash = self.compute_file_hash(source_path).await?;
        if actual_hash != expected_hash {
            return Err(AppError::InvalidInput(format!(
                "Staged blob digest mismatch: expected {expected_hash}, got {actual_hash}"
            )));
        }

        let lock = self.hash_lock(expected_hash);
        let _guard = lock.lock().await;
        let lease = self.leases.acquire(expected_hash);
        let (path, created) = self
            .place_in_library_named(source_path, expected_hash, filename)
            .await?;

        Ok(ImportedBlob {
            path,
            hash: expected_hash.to_owned(),
            lease,
            created,
        })
    }

    async fn exists_by_hash(&self, hash: &str) -> Result<bool> {
        if !is_blob_hash(hash) {
            return Ok(false);
        }
        Ok(self.hash_directory(hash).exists())
    }

    async fn get_path_by_hash(&self, hash: &str) -> Result<Option<PathBuf>> {
        if !is_blob_hash(hash) {
            return Ok(None);
        }

        let mut entries = match fs::read_dir(self.hash_directory(hash)).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => {
                return Err(AppError::FileStorage(format!(
                    "Failed to read hash directory: {error}"
                )))
            }
        };

        let entry = entries
            .next_entry()
            .await
            .map_err(|e| AppError::FileStorage(format!("Failed to read directory entry: {}", e)))?;

        Ok(entry.map(|entry| entry.path()))
    }

    fn owns(&self, path: &Path) -> bool {
        self.owned.holds(path)
    }

    async fn list_hashes(&self) -> Result<Vec<String>> {
        let mut entries = match fs::read_dir(&self.library_root).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => {
                return Err(AppError::FileStorage(format!(
                    "Failed to read library root: {error}"
                )))
            }
        };

        let mut hashes = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(|error| {
            AppError::FileStorage(format!("Failed to read library entry: {error}"))
        })? {
            let name = entry.file_name().to_string_lossy().to_string();
            if !is_blob_hash(&name) {
                tracing::debug!(
                    entry = %name,
                    "Skipping library entry that is not a blob directory"
                );
                continue;
            }
            match entry.metadata().await {
                Ok(metadata) if metadata.is_dir() => hashes.push(name),
                Ok(_) => tracing::debug!(entry = %name, "Skipping non-directory library entry"),
                Err(error) => {
                    tracing::debug!(entry = %name, %error, "Skipping unreadable library entry");
                }
            }
        }

        Ok(hashes)
    }

    async fn remove_if_unreferenced(
        &self,
        hash: &str,
        refs: &dyn BlobReferenceCheck,
    ) -> Result<BlobRemoval> {
        if !is_blob_hash(hash) {
            return Err(AppError::InvalidInput(format!(
                "Not a library blob hash, refusing to touch the filesystem: {hash}"
            )));
        }

        let lock = self.hash_lock(hash);
        let _guard = lock.lock().await;

        if self.leases.is_leased(hash) {
            return Ok(BlobRemoval::Retained(RetainReason::Leased));
        }
        // Re-read references under the lock: a document committed since the
        // caller built its own list is still seen here.
        if refs.is_referenced(hash).await? {
            return Ok(BlobRemoval::Retained(RetainReason::Referenced));
        }

        let hash_dir = self.hash_directory(hash);
        let Some(bytes_freed) = Self::directory_size(&hash_dir).await? else {
            return Ok(BlobRemoval::Retained(RetainReason::Missing));
        };

        fs::remove_dir_all(&hash_dir).await.map_err(|error| {
            AppError::FileStorage(format!(
                "Failed to remove library blob {}: {error}",
                hash_dir.display()
            ))
        })?;

        tracing::info!(%hash, bytes_freed, "Removed unreferenced library blob");
        Ok(BlobRemoval::Removed { bytes_freed })
    }

    async fn sweep_stale_tmp_files(&self, max_age: std::time::Duration) -> Result<usize> {
        ContentAddressedStorage::sweep_stale_tmp_files(self, max_age).await
    }
}

#[cfg(test)]
#[path = "content_addressed_storage_tests.rs"]
mod tests;
