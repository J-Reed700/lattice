//! Saving a file the person edited: the one place Explorer writes to a folder.
//!
//! Lattice edits and saves files and does nothing else to a folder: it never
//! creates, renames or deletes a file, and it never stages or commits. The
//! rules live in `lattice_core::domain::file_edit` (what a fingerprint is,
//! how line endings and the byte-order mark are put back, the size limit);
//! this module reads and writes the bytes.
//!
//! A save names the version the editor started from by its fingerprint, the
//! SHA-256 of the file's bytes. If the file on disk is not that version,
//! nothing is written and the reply carries the disk's text, so the person
//! can compare and choose.
//!
//! The write is atomic: a temporary file in the same folder, given the
//! original's permissions and flushed to disk, is renamed over the real file,
//! and the folder is flushed too. A file that is a symlink is written through
//! to its target inside the folder; the link stays a link.
//!
//! There is a small window between reading the file to check its fingerprint
//! and renaming the new one over it, and another program that writes in it
//! loses its write. It is not closed with a lock: the editors people use
//! beside Lattice do not take one, so a lock here would protect from nothing.
//! The window is the time to hash a file of at most a couple of megabytes.
//!
//! What is checked about the file and what is read from it come from one open
//! handle, which refuses a link put in the file's place after its path was
//! resolved. The rename goes by path and is not guarded further: a program
//! that can swap folders under a running save can already write whatever the
//! save could reach, and the links already in the folder were followed when
//! the path was resolved.
//!
//! What a rename does not carry over is the file's identity: its owner, its
//! extended attributes and any hard links to it are not kept.
//!
//! A refusal of this module's own is an `InvalidInput`, whose message reaches
//! the person as written.

use super::dto::SaveOutcomeDto;
use super::fs::{fingerprint_of, read_prefix, MAX_TEXT_BYTES};
use lattice_core::domain::file_edit::{
    check_path, decide, DiskText, EditedText, FileEditError, Fingerprint, SaveDecision,
};
use lattice_core::shared::fs::scope::Scope;
use lattice_core::shared::{AppError, Result};
use std::fs::{File, Permissions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The most of the file's own name kept in its temporary file's name, so the
/// longest names a folder allows still have room for the rest.
const TEMP_NAME_KEPT_BYTES: usize = 100;

fn refusal(error: FileEditError) -> AppError {
    AppError::InvalidInput(error.to_string())
}

/// Saves `text` over the file at `path`, if the file is still the version
/// `expected` names.
///
/// `known` says the scope's folder is one the person opened in Explorer; the
/// command looks that up, because it needs the database and this does not.
pub fn save_file(
    scope: &Scope,
    known: bool,
    path: &str,
    expected: &str,
    text: &str,
) -> Result<SaveOutcomeDto> {
    if !known {
        return Err(AppError::InvalidInput(
            "Lattice only saves files in folders you've opened in Explorer.".to_string(),
        ));
    }
    let expected = Fingerprint::parse(expected).map_err(refusal)?;
    let file = scope.resolve_exact(path)?;
    check_path(&file.relative).map_err(refusal)?;
    // Where the file really is, whole: a link into `.git` is as much the
    // repository's own as a path there, and a folder opened from inside
    // `.git` has only paths that look harmless beside its own root.
    check_path(&file.canonical.to_string_lossy()).map_err(refusal)?;

    let unreadable = |error: std::io::Error| AppError::FileRead {
        path: file.relative.clone(),
        reason: error.to_string(),
    };
    let mut handle = file.open_file().map_err(unreadable)?;
    let metadata = handle.metadata().map_err(unreadable)?;
    if !metadata.is_file() {
        return Err(AppError::InvalidInput(format!(
            "Not a file: {}",
            file.relative
        )));
    }
    // The rename would replace a read-only file without a word, so the
    // person's own protection is checked here.
    if metadata.permissions().readonly() {
        return Err(AppError::InvalidInput(format!(
            "{} is read-only. Change its permissions to save it.",
            file.relative
        )));
    }

    let (bytes, too_large) = read_prefix(&mut handle, MAX_TEXT_BYTES).map_err(unreadable)?;
    drop(handle);
    if too_large {
        // It is not what the editor started from, which was read whole, but it
        // is too large to show beside the person's changes.
        return Err(AppError::InvalidInput(format!(
            "{} changed on disk and is now too large for Lattice to open, so nothing was saved.",
            file.relative
        )));
    }
    let on_disk = fingerprint_of(&bytes);

    let decision = decide(&expected, &on_disk);
    let disk = DiskText::read(&bytes).map_err(|error| match decision {
        SaveDecision::Write => refusal(error),
        // The disk's version cannot be shown beside the person's changes.
        SaveDecision::Conflict => AppError::InvalidInput(format!(
            "{} changed on disk since you opened it. {error}",
            file.relative
        )),
    })?;
    if decision == SaveDecision::Conflict {
        return Ok(SaveOutcomeDto::Conflict {
            fingerprint: on_disk.to_string(),
            text: disk.into_text(),
        });
    }

    let edited = EditedText::new(text, disk.line_ending(), disk.has_bom()).map_err(refusal)?;
    let new_bytes = edited.into_bytes();
    // Nothing changed, so there is nothing to put on disk, and the file's
    // modified time stays what it was.
    if new_bytes == bytes {
        return Ok(SaveOutcomeDto::Saved {
            fingerprint: on_disk.to_string(),
        });
    }

    write_atomically(&file.canonical, &new_bytes, metadata.permissions()).map_err(|error| {
        AppError::InvalidInput(format!(
            "Couldn't save {}: {error}. The file was not changed.",
            file.relative
        ))
    })?;
    Ok(SaveOutcomeDto::Saved {
        fingerprint: fingerprint_of(&new_bytes).to_string(),
    })
}

/// A name for the temporary file beside `real`, which no other write picks:
/// `.<name>.lattice-<uuid>.tmp`. The name is cut where it is long.
fn temp_path(real: &Path) -> PathBuf {
    let name = real
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut kept = String::new();
    for character in name.chars() {
        if kept.len() + character.len_utf8() > TEMP_NAME_KEPT_BYTES {
            break;
        }
        kept.push(character);
    }
    real.with_file_name(format!(".{kept}.lattice-{}.tmp", uuid::Uuid::new_v4()))
}

/// Replaces `real` with `bytes` all at once: either the whole new file is
/// there, or the old one is untouched. The temporary file is removed when any
/// step after it was made fails.
pub(super) fn write_atomically(
    real: &Path,
    bytes: &[u8],
    permissions: Permissions,
) -> std::io::Result<()> {
    let directory = real.parent().ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::InvalidInput, "the file has no folder")
    })?;
    let temp = temp_path(real);
    // Nothing exists yet if this fails, so there is nothing to clean up.
    let mut file = create_private(&temp)?;
    let written = write_and_flush(&mut file, bytes, permissions);
    drop(file);
    let replaced = written.and_then(|()| std::fs::rename(&temp, real));
    if let Err(error) = replaced {
        // Best effort: the failure being reported is the one that matters.
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    // The file is replaced; whether the folder's own record of it reaches the
    // disk is a matter of durability, and not worth calling the save failed.
    if let Err(error) = sync_directory(directory) {
        tracing::debug!(%error, folder = %directory.display(), "Could not flush the folder after a save");
    }
    Ok(())
}

/// Makes the temporary file at `path`, which only its owner can read until
/// [`write_and_flush`] gives it the original's permissions. A new file is
/// otherwise made readable by others, and a `0600` file (keys, `.env`) would
/// sit in that state with its new text in it.
///
/// `create_new`: never open a file that is already there, so a clash is an
/// error and not a write into someone else's file.
fn create_private(path: &Path) -> std::io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

/// Writes the text while the file is still private, then gives it the
/// original's permissions: the text is never readable by more than it was.
fn write_and_flush(file: &mut File, bytes: &[u8], permissions: Permissions) -> std::io::Result<()> {
    file.write_all(bytes)?;
    file.set_permissions(permissions)?;
    file.sync_all()
}

/// Flushes the folder, so the rename itself survives a crash. Windows has no
/// way to open a folder for this.
#[cfg(unix)]
fn sync_directory(directory: &Path) -> std::io::Result<()> {
    File::open(directory)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_directory: &Path) -> std::io::Result<()> {
    Ok(())
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod tests;
