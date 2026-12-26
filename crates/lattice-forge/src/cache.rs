//! The forge content cache (design §11.4).
//!
//! Files read through a forge's API are kept on disk, outside `lattice.db`,
//! so a change request can be read again without asking again and, once
//! cloned, without the cache at all. Two kinds of entry:
//!
//! - `blobs/<aa>/<id>`: a file's bytes, named by git's blob id for them.
//!   Content-addressed, so the same file under two commits or two paths is
//!   kept once, and a blob whose bytes no longer hash to its name is
//!   discarded rather than served.
//! - `refs/<aa>/<hash>`: which blob a `(host, project, commit, path)` named
//!   when it was read. A commit's files never change, so a ref never goes
//!   stale; it can only lose its blob, which reads as a miss.
//!
//! The cache holds at most `max_bytes` and drops the least recently used
//! entries first. Every write goes to `tmp/` and is renamed into place, so
//! a crash or a second reader never sees half a file. Any failure to read
//! the cache is a miss, and any failure to write it is logged and ignored:
//! the cache only ever saves a request.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lattice_core::domain::git_review::{BlobId, CommitId, ObjectFormat};
use lattice_core::shared::error::Result;
use parking_lot::Mutex;
use sha2::{Digest, Sha256};

use crate::content::git_blob_id;

/// What a read of a file is keyed by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ContentKey {
    pub host: String,
    pub project: String,
    pub commit: CommitId,
    pub path: String,
}

impl ContentKey {
    fn digest(&self) -> String {
        let mut hasher = Sha256::new();
        for part in [
            self.host.as_str(),
            self.project.as_str(),
            self.commit.as_str(),
            self.path.as_str(),
        ] {
            hasher.update(part.as_bytes());
            hasher.update([0u8]);
        }
        hex::encode(hasher.finalize())
    }
}

#[derive(Debug)]
struct Entry {
    size: u64,
    /// Larger is more recent. Milliseconds since the epoch, kept strictly
    /// increasing within a run so that two uses in one millisecond order.
    used: u64,
}

#[derive(Debug, Default)]
struct State {
    entries: HashMap<PathBuf, Entry>,
    total: u64,
    clock: u64,
}

impl State {
    fn stamp(&mut self) -> u64 {
        let now = unix_ms();
        self.clock = now.max(self.clock.saturating_add(1));
        self.clock
    }

    fn touch(&mut self, relative: &Path) {
        let stamp = self.stamp();
        if let Some(entry) = self.entries.get_mut(relative) {
            entry.used = stamp;
        }
    }

    fn insert(&mut self, relative: PathBuf, size: u64) {
        let stamp = self.stamp();
        if let Some(previous) = self.entries.insert(relative, Entry { size, used: stamp }) {
            self.total = self.total.saturating_sub(previous.size);
        }
        self.total = self.total.saturating_add(size);
    }

    fn forget(&mut self, relative: &Path) {
        if let Some(entry) = self.entries.remove(relative) {
            self.total = self.total.saturating_sub(entry.size);
        }
    }
}

/// A temporary file this old was left by a write that never finished. A
/// younger one may be a write in flight, which is not the cache's to remove.
const STALE_TEMP: Duration = Duration::from_secs(60 * 60);

#[derive(Debug)]
pub(crate) struct ContentCache {
    root: PathBuf,
    max_bytes: u64,
    state: Mutex<State>,
    /// Set once the directory has been read into `state`.
    loaded: OnceLock<()>,
    temp_counter: AtomicU64,
}

impl ContentCache {
    /// A cache under `root`, which is created when first written. Reads
    /// nothing until first used.
    pub(crate) fn new(root: PathBuf, max_bytes: u64) -> Self {
        Self {
            root,
            max_bytes,
            state: Mutex::new(State::default()),
            loaded: OnceLock::new(),
            temp_counter: AtomicU64::new(0),
        }
    }

    /// The bytes read for `key` earlier, if the cache still has them.
    pub(crate) async fn get(self: &Arc<Self>, key: ContentKey) -> Option<Vec<u8>> {
        let cache = Arc::clone(self);
        tokio::task::spawn_blocking(move || cache.get_blocking(&key))
            .await
            .ok()
            .flatten()
    }

    /// Keeps `bytes`, which `key` named and which git hashes to `blob`.
    /// Never fails the read that called it: a cache that can't be written
    /// is logged and left alone.
    pub(crate) async fn put(self: &Arc<Self>, key: ContentKey, blob: BlobId, bytes: Vec<u8>) {
        let cache = Arc::clone(self);
        let outcome =
            tokio::task::spawn_blocking(move || cache.put_blocking(&key, &blob, &bytes)).await;
        match outcome {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::debug!(%error, "forge content cache write failed"),
            Err(error) => tracing::debug!(%error, "forge content cache write did not finish"),
        }
    }

    fn get_blocking(&self, key: &ContentKey) -> Option<Vec<u8>> {
        self.load();
        let ref_relative = ref_relative_path(&key.digest());
        let id_text = fs::read_to_string(self.root.join(&ref_relative)).ok()?;
        let Ok(blob) = BlobId::parse(id_text.trim()) else {
            self.discard(&ref_relative);
            return None;
        };
        let blob_relative = blob_relative_path(&blob);
        let Ok(bytes) = fs::read(self.root.join(&blob_relative)) else {
            self.discard(&ref_relative);
            return None;
        };
        if !hashes_to(&bytes, &blob) {
            tracing::debug!("forge content cache entry no longer matches its name; dropping it");
            self.discard(&blob_relative);
            self.discard(&ref_relative);
            return None;
        }
        let mut state = self.state.lock();
        state.touch(&ref_relative);
        state.touch(&blob_relative);
        drop(state);
        self.mark_used_on_disk(&ref_relative);
        self.mark_used_on_disk(&blob_relative);
        Some(bytes)
    }

    fn put_blocking(&self, key: &ContentKey, blob: &BlobId, bytes: &[u8]) -> Result<()> {
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if size > self.max_bytes {
            return Ok(());
        }
        self.load();
        let blob_relative = blob_relative_path(blob);
        let blob_path = self.root.join(&blob_relative);
        if !blob_path.exists() {
            self.write_atomically(&blob_path, bytes)?;
        }
        self.state.lock().insert(blob_relative.clone(), size);

        let ref_relative = ref_relative_path(&key.digest());
        let ref_bytes = blob.as_str().as_bytes();
        self.write_atomically(&self.root.join(&ref_relative), ref_bytes)?;
        self.state.lock().insert(
            ref_relative.clone(),
            u64::try_from(ref_bytes.len()).unwrap_or(u64::MAX),
        );

        self.evict(&[blob_relative, ref_relative]);
        Ok(())
    }

    /// Writes `bytes` to a temporary file beside the cache and renames it to
    /// `path`, so `path` is either absent or whole.
    fn write_atomically(&self, path: &Path, bytes: &[u8]) -> Result<()> {
        let temp_dir = self.root.join("tmp");
        fs::create_dir_all(&temp_dir)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let temp = temp_dir.join(format!(
            "{}-{}-{}",
            std::process::id(),
            self.temp_counter.fetch_add(1, Ordering::Relaxed),
            unix_ms()
        ));
        let written = (|| -> std::io::Result<()> {
            {
                let mut file = fs::File::create(&temp)?;
                file.write_all(bytes)?;
            }
            // Close the handle before renaming (required on Windows) and skip
            // `sync_all()`: this is a disposable cache that verifies blob hashes on read.
            fs::rename(&temp, path)
        })();
        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(error.into());
        }
        Ok(())
    }

    /// Reads the cache directory once, so a restart keeps what the last run
    /// left and counts it against the limit. Every first use waits for the
    /// read, since nothing is known before it, but the entries' lock is not
    /// held while the directory is walked, only to put what was found in it.
    fn load(&self) {
        self.loaded.get_or_init(|| {
            sweep_stale_temporary_files(&self.root.join("tmp"));
            let found = scan(&self.root);
            let overflow = {
                let mut state = self.state.lock();
                for (relative, size, used) in found {
                    state.total = state.total.saturating_add(size);
                    state.clock = state.clock.max(used);
                    state.entries.insert(relative, Entry { size, used });
                }
                state.total > self.max_bytes
            };
            if overflow {
                self.evict(&[]);
            }
        });
    }

    /// Drops the least recently used entries until the cache fits, never
    /// the `keep` entries just written.
    fn evict(&self, keep: &[PathBuf]) {
        let mut doomed: Vec<PathBuf> = Vec::new();
        {
            let mut state = self.state.lock();
            if state.total <= self.max_bytes {
                return;
            }
            let mut order: Vec<(PathBuf, u64, u64)> = state
                .entries
                .iter()
                .filter(|(relative, _)| !keep.contains(relative))
                .map(|(relative, entry)| (relative.clone(), entry.used, entry.size))
                .collect();
            order.sort_by_key(|(_, used, _)| *used);
            for (relative, _, _) in order {
                if state.total <= self.max_bytes {
                    break;
                }
                state.forget(&relative);
                doomed.push(relative);
            }
        }
        for relative in doomed {
            let _ = fs::remove_file(self.root.join(relative));
        }
    }

    /// Removes an entry that can't be served.
    fn discard(&self, relative: &Path) {
        self.state.lock().forget(relative);
        let _ = fs::remove_file(self.root.join(relative));
    }

    /// Records a use in the file's modification time, so a later run orders
    /// the entries as this one did. Best effort.
    fn mark_used_on_disk(&self, relative: &Path) {
        if let Ok(file) = fs::OpenOptions::new()
            .write(true)
            .open(self.root.join(relative))
        {
            let _ = file.set_modified(SystemTime::now());
        }
    }
}

/// Removes the temporary files an earlier run left behind: those old enough
/// not to be a write somebody is still making.
fn sweep_stale_temporary_files(temp_dir: &Path) {
    let Ok(leftovers) = fs::read_dir(temp_dir) else {
        return;
    };
    for leftover in leftovers.flatten() {
        let stale = leftover
            .metadata()
            .and_then(|metadata| metadata.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age >= STALE_TEMP);
        if stale {
            let _ = fs::remove_file(leftover.path());
        }
    }
}

/// Every entry under `root`: its path relative to it, its size, and when it
/// was last used (its modification time), oldest first, so that stamps handed
/// out from here on stay above every loaded entry's while keeping their order.
fn scan(root: &Path) -> Vec<(PathBuf, u64, u64)> {
    let mut found: Vec<(PathBuf, u64, u64)> = Vec::new();
    for kind in ["blobs", "refs"] {
        let Ok(shards) = fs::read_dir(root.join(kind)) else {
            continue;
        };
        for shard in shards.flatten() {
            let Ok(files) = fs::read_dir(shard.path()) else {
                continue;
            };
            for file in files.flatten() {
                let Ok(metadata) = file.metadata() else {
                    continue;
                };
                if !metadata.is_file() {
                    continue;
                }
                let used = metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |since| {
                        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
                    });
                let relative = Path::new(kind)
                    .join(shard.file_name())
                    .join(file.file_name());
                found.push((relative, metadata.len(), used));
            }
        }
    }
    found.sort_by_key(|(_, _, used)| *used);
    found
}

fn blob_relative_path(blob: &BlobId) -> PathBuf {
    let id = blob.as_str();
    Path::new("blobs")
        .join(id.get(..2).unwrap_or("00"))
        .join(id)
}

fn ref_relative_path(digest: &str) -> PathBuf {
    Path::new("refs")
        .join(digest.get(..2).unwrap_or("00"))
        .join(digest)
}

/// Whether `bytes` are the blob `id` names, in the format `id` is in.
fn hashes_to(bytes: &[u8], id: &BlobId) -> bool {
    let format: ObjectFormat = id.format();
    git_blob_id(bytes, format).is_ok_and(|actual| actual == *id)
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

#[cfg(test)]
#[path = "cache_tests.rs"]
mod tests;
