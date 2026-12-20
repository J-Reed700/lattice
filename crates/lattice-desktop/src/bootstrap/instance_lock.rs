//! Shared cross-process instance lock for a Lattice data directory.
//!
//! Both the desktop application (`bootstrap::app`) and the headless hub server
//! (`bin/lattice-hub`) acquire `data_dir/.lattice.lock` before opening
//! `lattice.db`. `tauri_plugin_single_instance` only guards against two GUI
//! launches; this OS file lock prevents a desktop app and a headless server
//! (or two headless servers) from migrating, sweeping, or mutating the same
//! SQLite database concurrently.

use lattice_core::shared::error::{AppError, Result};
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Lock filename placed directly inside the Lattice data directory.
pub const LOCK_FILE_NAME: &str = ".lattice.lock";

/// Holds the exclusive OS file lock for a data directory until dropped.
///
/// The lock file is intentionally never unlinked on drop: unlinking an
/// advisory lock file lets a waiting/racing process open a new inode and
/// acquire a second lock simultaneously.
#[derive(Debug)]
pub struct InstanceLockGuard {
    _file: File,
    path: PathBuf,
}

impl InstanceLockGuard {
    /// Path to the lock file held by this guard.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

/// Acquire an exclusive non-blocking lock on `data_dir/.lattice.lock`.
///
/// Creates `data_dir` if it does not already exist. Returns an actionable
/// error immediately if another Lattice desktop or `lattice-hub` process
/// already holds the lock.
pub fn acquire_instance_lock(data_dir: &Path) -> Result<InstanceLockGuard> {
    std::fs::create_dir_all(data_dir).map_err(|err| {
        AppError::Database(format!(
            "Failed to create data directory {}: {err}",
            data_dir.display()
        ))
    })?;

    let lock_path = data_dir.join(LOCK_FILE_NAME);
    // Do NOT pass `.truncate(true)`: truncating before acquiring the lock
    // would erase the current holder's PID before `try_lock` fails.
    let mut file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|err| {
            AppError::Database(format!(
                "Failed to open instance lock file {}: {err}",
                lock_path.display()
            ))
        })?;

    match file.try_lock() {
        Ok(()) => {
            write_holder_info(&mut file, &lock_path);
            Ok(InstanceLockGuard {
                _file: file,
                path: lock_path,
            })
        }
        Err(TryLockError::WouldBlock) => {
            let holder = read_holder_info(&mut file);
            let detail = match holder {
                Some(info) => format!(" (held by {info})"),
                None => String::new(),
            };
            Err(AppError::Database(format!(
                "Another Lattice desktop or lattice-hub process is already using {}{detail}. \
                 Close the other instance before starting this one (lock file: {}).",
                data_dir.display(),
                lock_path.display()
            )))
        }
        Err(TryLockError::Error(err)) => Err(AppError::Database(format!(
            "Failed to acquire instance lock {}: {err}",
            lock_path.display()
        ))),
    }
}

fn write_holder_info(file: &mut File, path: &Path) {
    let payload = format!("pid={}\n", std::process::id());
    let write_res = file
        .set_len(0)
        .and_then(|()| file.seek(SeekFrom::Start(0)))
        .and_then(|_| file.write_all(payload.as_bytes()))
        .and_then(|()| file.flush());
    if let Err(err) = write_res {
        tracing::warn!(
            path = %path.display(),
            error = %err,
            "Acquired instance lock but failed to write holder PID metadata"
        );
    }
}

fn read_holder_info(file: &mut File) -> Option<String> {
    if file.seek(SeekFrom::Start(0)).is_err() {
        return None;
    }
    let mut buf = String::new();
    // Holder metadata is a tiny diagnostic line (`pid=12345\n`); cap the read
    // so a corrupted lock file cannot allocate unbounded memory on error.
    let read_ok = std::io::Read::by_ref(file)
        .take(256)
        .read_to_string(&mut buf)
        .is_ok();
    if !read_ok {
        return None;
    }
    let trimmed = buf.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn second_acquisition_fails_until_first_guard_drops() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire_instance_lock(dir.path()).unwrap();
        assert_eq!(first.path(), dir.path().join(LOCK_FILE_NAME));

        let contents = std::fs::read_to_string(first.path()).unwrap();
        assert_eq!(contents, format!("pid={}\n", std::process::id()));

        let err = acquire_instance_lock(dir.path()).unwrap_err();
        let message = err.to_string();
        assert!(
            message.contains("Another Lattice desktop or lattice-hub process"),
            "unexpected error: {message}"
        );
        assert!(
            message.contains(&format!("pid={}", std::process::id())),
            "error should include holder PID: {message}"
        );

        drop(first);

        let reacquired = acquire_instance_lock(dir.path()).unwrap();
        assert!(reacquired.path().is_file());
    }

    #[test]
    fn distinct_data_directories_do_not_conflict() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let _guard_a = acquire_instance_lock(dir_a.path()).unwrap();
        let _guard_b = acquire_instance_lock(dir_b.path()).unwrap();
    }
}
