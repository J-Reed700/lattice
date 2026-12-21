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
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Lock filename placed directly inside the Lattice data directory.
pub const LOCK_FILE_NAME: &str = ".lattice.lock";

/// Sibling metadata filename storing the lock holder's PID so Windows
/// mandatory file locks on [`.lattice.lock`](LOCK_FILE_NAME) do not block
/// diagnostics when a second instance fails to acquire the lock.
pub const LOCK_PID_FILE_NAME: &str = ".lattice.lock.pid";

/// Holds the exclusive OS file lock for a data directory until dropped.
///
/// The lock file itself is intentionally never unlinked on drop: unlinking an
/// advisory lock file lets a waiting/racing process open a new inode and
/// acquire a second lock simultaneously. Only the sibling PID file is removed
/// best-effort before the OS lock is released.
#[derive(Debug)]
pub struct InstanceLockGuard {
    _file: File,
    path: PathBuf,
    pid_path: PathBuf,
}

impl InstanceLockGuard {
    /// Path to the lock file held by this guard.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Path to the sibling PID metadata file written while the lock is held.
    pub fn pid_path(&self) -> &Path {
        &self.pid_path
    }
}

impl Drop for InstanceLockGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.pid_path);
    }
}

/// Outcome of a non-blocking attempt to acquire `data_dir/.lattice.lock`.
#[derive(Debug)]
pub enum InstanceLockAttempt {
    /// Lock acquired; hold the guard for the lifetime of the operation.
    Acquired(InstanceLockGuard),
    /// Another Lattice desktop or `lattice-hub` process already holds the lock.
    /// Carries a human-readable diagnostic describing the holder when known.
    Busy(String),
}

/// Attempt to acquire an exclusive non-blocking lock on `data_dir/.lattice.lock`
/// without treating contention as an error.
pub fn try_acquire_instance_lock(data_dir: &Path) -> Result<InstanceLockAttempt> {
    std::fs::create_dir_all(data_dir).map_err(|err| {
        AppError::Database(format!(
            "Failed to create data directory {}: {err}",
            data_dir.display()
        ))
    })?;

    let lock_path = data_dir.join(LOCK_FILE_NAME);
    let pid_path = data_dir.join(LOCK_PID_FILE_NAME);
    // Keep `.lattice.lock` strictly for the OS lock so mandatory Windows locks
    // never block reading PID diagnostics from `.lattice.lock.pid`.
    let file = OpenOptions::new()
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
            write_holder_info(&pid_path);
            Ok(InstanceLockAttempt::Acquired(InstanceLockGuard {
                _file: file,
                path: lock_path,
                pid_path,
            }))
        }
        Err(TryLockError::WouldBlock) => {
            let holder = read_holder_info(&pid_path);
            let detail = match holder {
                Some(info) => format!(" (held by {info})"),
                None => String::new(),
            };
            Ok(InstanceLockAttempt::Busy(format!(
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

/// Acquire an exclusive non-blocking lock on `data_dir/.lattice.lock`.
///
/// Creates `data_dir` if it does not already exist. Returns an actionable
/// error immediately if another Lattice desktop or `lattice-hub` process
/// already holds the lock.
pub fn acquire_instance_lock(data_dir: &Path) -> Result<InstanceLockGuard> {
    match try_acquire_instance_lock(data_dir)? {
        InstanceLockAttempt::Acquired(guard) => Ok(guard),
        InstanceLockAttempt::Busy(message) => Err(AppError::Database(message)),
    }
}

fn write_holder_info(pid_path: &Path) {
    let payload = format!("pid={}\n", std::process::id());
    let write_res = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(pid_path)
        .and_then(|mut file| {
            file.write_all(payload.as_bytes())?;
            file.flush()
        });
    if let Err(err) = write_res {
        tracing::warn!(
            path = %pid_path.display(),
            error = %err,
            "Acquired instance lock but failed to write holder PID metadata"
        );
    }
}

fn read_holder_info(pid_path: &Path) -> Option<String> {
    let file = File::open(pid_path).ok()?;
    let mut buf = String::new();
    // Holder metadata is a tiny diagnostic line (`pid=12345\n`); cap the read
    // so a corrupted PID file cannot allocate unbounded memory on error.
    let read_ok = file.take(256).read_to_string(&mut buf).is_ok();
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
        assert_eq!(first.pid_path(), dir.path().join(LOCK_PID_FILE_NAME));

        let contents = std::fs::read_to_string(first.pid_path()).unwrap();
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

        let pid_path = first.pid_path().to_path_buf();
        drop(first);
        assert!(!pid_path.exists());

        let reacquired = acquire_instance_lock(dir.path()).unwrap();
        assert!(reacquired.path().is_file());
        assert!(reacquired.pid_path().is_file());
    }

    #[test]
    fn distinct_data_directories_do_not_conflict() {
        let dir_a = tempfile::tempdir().unwrap();
        let dir_b = tempfile::tempdir().unwrap();
        let _guard_a = acquire_instance_lock(dir_a.path()).unwrap();
        let _guard_b = acquire_instance_lock(dir_b.path()).unwrap();
    }

    #[test]
    fn try_acquire_reports_busy_instead_of_error_when_held() {
        let dir = tempfile::tempdir().unwrap();
        let guard = match try_acquire_instance_lock(dir.path()).unwrap() {
            InstanceLockAttempt::Acquired(guard) => guard,
            InstanceLockAttempt::Busy(msg) => panic!("expected Acquired, got Busy: {msg}"),
        };
        match try_acquire_instance_lock(dir.path()).unwrap() {
            InstanceLockAttempt::Busy(msg) => {
                assert!(msg.contains("Another Lattice desktop or lattice-hub process"));
            }
            InstanceLockAttempt::Acquired(_) => panic!("expected Busy while held"),
        }
        drop(guard);
        assert!(matches!(
            try_acquire_instance_lock(dir.path()).unwrap(),
            InstanceLockAttempt::Acquired(_)
        ));
    }
}
