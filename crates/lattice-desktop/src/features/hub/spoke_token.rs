//! The spoke's Hub token on disk: one owner-only file per saved connection.
//!
//! Every save writes a new file, so one that fails part-way leaves the working
//! connection's token alone. Files that no saved connection uses are removed
//! afterwards.
//!
//! Token files change only while the caller holds the database's write
//! transaction, from writing one until the settings that name it are saved. A
//! clean-up therefore never takes a file about to be saved for an unused one.

use crate::features::hub::repository::spoke_store;
use lattice_core::shared::error::{AppError, Result};
use lattice_core::shared::persistence::Database;
use std::io::Write;
use std::path::{Path, PathBuf};
use uuid::Uuid;

const PREFIX: &str = ".lattice-hub-spoke.";
const SUFFIX: &str = ".token";

/// Writes `token` to a new file that only the owner can read, and returns where.
pub fn write_new(data_dir: &Path, token: &str) -> Result<PathBuf> {
    let failed = |error: std::io::Error| {
        AppError::InternalError(format!("Couldn't save the Hub token: {error}"))
    };
    std::fs::create_dir_all(data_dir).map_err(failed)?;
    let path = data_dir.join(format!("{PREFIX}{}{SUFFIX}", Uuid::new_v4().simple()));
    if let Err(error) = write_owner_only(&path, token) {
        discard(&path);
        return Err(failed(error));
    }
    Ok(path)
}

fn write_owner_only(path: &Path, token: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    writeln!(file, "{token}")?;
    file.sync_all()
}

/// Removes a token file that is not in use.
pub fn discard(path: &Path) {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => tracing::warn!(%error, "Could not remove an unused Hub token file"),
    }
}

/// Removes every token file in `data_dir` except the one `keep` names.
///
/// Only the file name is compared: it is unique, while the folder may be spelled
/// differently from when the token was saved.
fn remove_unused(data_dir: &Path, keep: Option<&str>) {
    let keep = keep.and_then(|path| Path::new(path).file_name());
    let entries = match std::fs::read_dir(data_dir) {
        Ok(entries) => entries,
        Err(error) => {
            tracing::warn!(%error, "Could not look for unused Hub token files");
            return;
        }
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_token = name
            .to_str()
            .is_some_and(|name| name.starts_with(PREFIX) && name.ends_with(SUFFIX));
        if is_token && keep != Some(name.as_os_str()) {
            discard(&entry.path());
        }
    }
}

/// Removes the token files that the saved settings no longer name.
pub async fn clean_up(db: &Database, data_dir: &Path) -> Result<()> {
    let mut tx = db.begin_write().await?;
    let settings = spoke_store::load_spoke_settings_in(tx.reading()).await?;
    remove_unused(data_dir, settings.credential_ref.as_deref());
    tx.rollback().await?;
    Ok(())
}
