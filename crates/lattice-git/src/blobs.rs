//! One version of one file as text (design §6.6).
//!
//! A version comes from the object store (a blob id), from the index (the
//! staged version of a path) or from the worktree (the file on disk, read
//! through the folder's scope so a symlink pointing out is refused). Whatever
//! the source, the result is the same: the bytes decoded for display, with
//! what a column needs to know about them (binary, too large, lossy, line
//! endings) decided here once.
//!
//! Every result carries the id of what was read: the blob's id for the object
//! store and the index, and for a worktree file the id `changes` gave that
//! file (the hash of its bytes, or the synthetic id of a file past the hashing
//! cap), so a version recorded by one is found again by the other.
//!
//! Binary means a NUL byte in the first 8 KiB, or a `-diff` / `binary`
//! attribute where the source has a path to look the attribute up for. A blob
//! read by id alone has no path, so only its bytes decide; the caller that
//! knows the path combines it with `attributes()`.

use crate::attributes;
use crate::error::{no_blob, no_file, outside_folder, read_failed, unrepresentable};
use crate::ids::{blob_id, hex, object_id, path_bytes};
use crate::limits::{BINARY_SNIFF_BYTES, HASH_FILE_BYTES};
use crate::repo::GixRepository;
use crate::view;
use crate::worktree::{hash_bytes, link_text, unhashed_id, Files, Present, Probe};
use gix::ObjectId;
use lattice_core::application::ports::git_repository::{
    BlobSource, FileText, LineEnding, ReadLimits,
};
use lattice_core::domain::git_review::{line_count, BlobId, FileMode, RepoPath};
use lattice_core::shared::error::{AppError, Result};
use std::fs::File;
use std::io::Read;

const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];

pub(crate) fn read(
    repo: &GixRepository,
    source: &BlobSource,
    limits: &ReadLimits,
) -> Result<FileText> {
    let handle = repo.handle();
    match source {
        BlobSource::Blob(id) => read_object(&handle, object_id(id.as_str())?, limits, false),
        BlobSource::IndexEntry(path) => {
            let index = handle
                .index_or_empty()
                .map_err(|err| read_failed("the staged files", err))?;
            let (id, is_file) = match index.entry_by_path(path_bytes(path)) {
                Some(entry) => (
                    entry.id,
                    !(entry.mode.is_submodule() || entry.mode.is_sparse()),
                ),
                // A sparse index keeps a collapsed folder as one entry; the
                // file is in that folder's tree.
                None => match view::sparse_entry_at(&handle, path)? {
                    Some((id, mode)) => (
                        id,
                        matches!(
                            view::file_mode(mode.kind()),
                            Some(FileMode::Regular | FileMode::Executable | FileMode::Symlink)
                        ),
                    ),
                    None => return Err(no_file(path.as_str())),
                },
            };
            if !is_file {
                return Err(AppError::InvalidInput(format!(
                    "{path} is a folder or a submodule, not a file."
                )));
            }
            read_object(&handle, id, limits, marked_binary(&handle, path))
        }
        BlobSource::WorktreeFile(path) => read_worktree(repo, &handle, path, limits),
    }
}

/// Whether `.gitattributes` says the path has no text diff. A lookup that
/// fails is logged and reads as "text": the bytes still get sniffed.
fn marked_binary(handle: &gix::Repository, path: &RepoPath) -> bool {
    match attributes::lookup(handle, path) {
        Ok(found) => !found.diff,
        Err(err) => {
            tracing::warn!("couldn't read the attributes of {path}: {err}");
            false
        }
    }
}

fn read_object(
    handle: &gix::Repository,
    id: ObjectId,
    limits: &ReadLimits,
    marked_binary: bool,
) -> Result<FileText> {
    // The empty file is the one blob whose content is known without the
    // store: nothing may have written it, and an empty file on disk has this id.
    // A `-diff` attribute still makes it binary, as it does for any path.
    if id.is_empty_blob() {
        let version = blob_id(&id)?;
        return Ok(if marked_binary {
            binary(0, version)
        } else {
            describe(Vec::new(), version)
        });
    }
    let header = handle.find_header(id).map_err(|err| {
        if handle.has_object(id) {
            read_failed("a file version", err)
        } else {
            no_blob(&hex(&id))
        }
    })?;
    if header.kind() != gix::objs::Kind::Blob {
        return Err(unrepresentable(&hex(&id), "it is not a file version"));
    }
    let size = header.size();
    let version = blob_id(&id)?;
    if marked_binary {
        return Ok(binary(size, version));
    }
    if size > limits.max_bytes {
        // Not read: past the limit, and the object store can't hand over just
        // a prefix. A large binary file therefore shows as too large.
        return Ok(too_large(size, version));
    }
    let object = handle
        .find_object(id)
        .map_err(|err| read_failed("a file version", err))?;
    let mut blob = object
        .try_into_blob()
        .map_err(|err| unrepresentable(&hex(&id), err))?;
    Ok(describe(std::mem::take(&mut blob.data), version))
}

fn read_worktree(
    repo: &GixRepository,
    handle: &gix::Repository,
    path: &RepoPath,
    limits: &ReadLimits,
) -> Result<FileText> {
    let files = Files::new(&repo.root, handle)?;
    match files.probe(path, None) {
        Probe::Absent => Err(no_file(path.as_str())),
        Probe::Outside => Err(outside_folder(path.as_str())),
        // A symlink as git has it: its target path, as text. The link is
        // never followed, wherever it points.
        Probe::Present(present) if present.symlink => {
            let text = link_text(&present.read_from)?;
            let id = blob_id(&hash_bytes(handle, &text)?)?;
            // A `-diff` attribute reads a link as it reads a file, and the
            // staged link was read that way (`read_object`).
            if marked_binary(handle, path) {
                return Ok(binary(u64::try_from(text.len()).unwrap_or(u64::MAX), id));
            }
            Ok(describe(text, id))
        }
        Probe::Present(present) => read_file(
            handle,
            &files,
            &present,
            limits,
            marked_binary(handle, path),
        ),
    }
}

fn read_file(
    handle: &gix::Repository,
    files: &Files,
    present: &Present,
    limits: &ReadLimits,
    marked_binary: bool,
) -> Result<FileText> {
    let mut file = File::open(&present.read_from).map_err(|err| read_failed("a file", err))?;
    let size = file
        .metadata()
        .map_err(|err| read_failed("a file", err))?
        .len();
    // The id `changes` gave this file: hashed from its bytes, or the synthetic
    // one past the hashing cap. A file that isn't read in full is hashed (or
    // named) by `id_of`; one that is read in full is hashed from what was read.
    if marked_binary {
        return Ok(binary(size, blob_id(&files.id_of(handle, present)?)?));
    }
    if size > limits.max_bytes {
        // Only the first 8 KiB is read, to tell a large binary file from a
        // large text file.
        let mut head = Vec::new();
        (&mut file)
            .take(BINARY_SNIFF_BYTES as u64)
            .read_to_end(&mut head)
            .map_err(|err| read_failed("a file", err))?;
        let id = blob_id(&files.id_of(handle, present)?)?;
        return Ok(if head.contains(&0) {
            binary(size, id)
        } else {
            too_large(size, id)
        });
    }
    let mut bytes = Vec::new();
    // One byte past the limit, so a file that grew since it was measured is
    // noticed instead of silently cut.
    (&mut file)
        .take(limits.max_bytes.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|err| read_failed("a file", err))?;
    let read = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    if read > limits.max_bytes {
        // Only one byte past the limit was read; the file's size now is what
        // the column says it is.
        let grown = file.metadata().map_or(read, |found| found.len().max(read));
        return Ok(too_large(grown, blob_id(&files.id_of(handle, present)?)?));
    }
    let id = worktree_id(handle, present, &bytes)?;
    Ok(describe(bytes, id))
}

/// The id of a worktree file whose bytes were read in full: their hash, as
/// `changes` computes it, unless the file is past the hashing cap, in which
/// case `changes` named it by its path, size and time and so does this.
fn worktree_id(handle: &gix::Repository, present: &Present, bytes: &[u8]) -> Result<BlobId> {
    let id = if present.size > HASH_FILE_BYTES {
        unhashed_id(handle, present)?
    } else {
        hash_bytes(handle, bytes)?
    };
    blob_id(&id)
}

fn binary(size: u64, id: BlobId) -> FileText {
    FileText {
        id,
        text: None,
        binary: true,
        too_large: false,
        lossy: false,
        line_ending: LineEnding::default(),
        line_count: 0,
        size,
    }
}

fn too_large(size: u64, id: BlobId) -> FileText {
    FileText {
        id,
        text: None,
        binary: false,
        too_large: true,
        lossy: false,
        line_ending: LineEnding::default(),
        line_count: 0,
        size,
    }
}

/// Bytes as a column shows them: binary if they hold a NUL near the start,
/// else text with a UTF-8 byte-order mark stripped and anything that isn't
/// UTF-8 replaced, which is reported as `lossy`.
fn describe(mut bytes: Vec<u8>, id: BlobId) -> FileText {
    let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
    let head = bytes.get(..BINARY_SNIFF_BYTES).unwrap_or(&bytes);
    if head.contains(&0) {
        return binary(size, id);
    }
    if bytes.starts_with(&UTF8_BOM) {
        bytes.drain(..UTF8_BOM.len());
    }
    let (text, lossy) = match String::from_utf8(bytes) {
        Ok(text) => (text, false),
        Err(err) => (String::from_utf8_lossy(err.as_bytes()).into_owned(), true),
    };
    FileText {
        id,
        line_ending: line_ending(&text),
        line_count: line_count(&text),
        text: Some(text),
        binary: false,
        too_large: false,
        lossy,
        size,
    }
}

/// `Lf` when no line ends in `\r\n` (including text with no line break at
/// all), `CrLf` when every line break is `\r\n`, `Mixed` otherwise.
fn line_ending(text: &str) -> LineEnding {
    let (mut crlf, mut lf) = (0usize, 0usize);
    let mut previous = 0u8;
    for byte in text.bytes() {
        if byte == b'\n' {
            if previous == b'\r' {
                crlf += 1;
            } else {
                lf += 1;
            }
        }
        previous = byte;
    }
    match (crlf, lf) {
        (0, _) => LineEnding::Lf,
        (_, 0) => LineEnding::CrLf,
        _ => LineEnding::Mixed,
    }
}

#[cfg(test)]
mod tests;
