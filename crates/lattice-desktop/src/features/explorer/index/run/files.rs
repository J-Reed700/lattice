//! Finding and reading files: the walk that lists a folder's candidates,
//! and what reading one changed file decides its rows become.

use super::StatusCell;
use crate::features::explorer::fs;
use crate::infrastructure::passage_index::chunking::lines::{self as chunker, Chunk};
use lattice_core::shared::fs::scope::Scope;
use lattice_core::shared::hash::sha256_hex;
use lattice_core::shared::Result;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use tokio_util::sync::CancellationToken;

/// The walk reports how many files it has found once per this many.
const SCAN_REPORT_EVERY: usize = 200;

/// A file the walk found, before it is read.
#[derive(Debug, Clone)]
pub(super) struct Candidate {
    pub(super) relative: String,
    pub(super) absolute: PathBuf,
    pub(super) size: i64,
    pub(super) mtime: i64,
}

pub(super) enum Walked {
    /// Every indexable file the walk found, ordered by relative path.
    Files(Vec<Candidate>),
    Cancelled,
}

/// What reading one changed file decided.
pub(super) enum Prepared {
    /// Same bytes as before; only the size or time moved.
    Touch,
    Replace {
        hash: String,
        chunks: Vec<Chunk>,
    },
    /// Gone or unreadable since the walk.
    Gone,
}

fn mtime_of(metadata: &std::fs::Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| {
            i64::try_from(since.as_nanos()).unwrap_or(i64::MAX)
        })
}

/// Whether the walk should consider a file at all: decided by name and regular
/// file metadata alone. Size decides nothing: a large text file is indexed
/// like any other, in passages.
pub(super) fn candidate(scope: &Scope, path: &Path) -> Option<Candidate> {
    let relative = scope.relative_of(path)?;
    if chunker::skipped_by_name(&relative) {
        return None;
    }
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    Some(Candidate {
        relative,
        absolute: path.to_path_buf(),
        size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
        mtime: mtime_of(&metadata),
    })
}

/// Every indexable file under `prefix`, the way `search_files` walks:
/// `.gitignore` honoured, `.git` skipped, symlinks not followed. Stops early
/// when `cancel` fires, so closing a folder does not wait out a large walk.
/// With `progress`, the count found so far shows as the status's total once
/// it passes what the total already says, so a rescan does not count down
/// from the last run's number to zero and back.
pub(super) fn walk(
    scope: &Scope,
    prefix: &str,
    cancel: &CancellationToken,
    progress: Option<&StatusCell>,
) -> Result<Walked> {
    let start = fs::walk_start(scope, Some(prefix))?;
    let mut files = Vec::new();
    let mut cancelled = false;
    fs::walk_files(scope, start.as_ref(), |path| {
        if cancel.is_cancelled() {
            cancelled = true;
            return false;
        }
        let Some(found) = candidate(scope, path) else {
            return true;
        };
        files.push(found);
        let count = files.len();
        if let Some(status) = progress.filter(|_| count.is_multiple_of(SCAN_REPORT_EVERY)) {
            let found = u32::try_from(count).unwrap_or(u32::MAX);
            status.update(|status| status.files_total = status.files_total.max(found));
        }
        true
    });
    if cancelled {
        return Ok(Walked::Cancelled);
    }
    files.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(Walked::Files(files))
}

/// The SHA-256 of everything `reader` yields, read in fixed-size blocks.
fn stream_sha256(mut reader: impl std::io::Read) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    let mut block = vec![0u8; fs::LINE_PIECE_BYTES];
    loop {
        let read = reader.read(&mut block)?;
        if read == 0 {
            return Ok(format!("{:x}", hasher.finalize()));
        }
        hasher.update(block.get(..read).unwrap_or_default());
    }
}

/// Reads one changed file and decides what its rows become, in constant
/// memory whatever its size. Binary files are known from their first bytes
/// and recorded with no chunks, identified by those bytes and the length, so
/// a 6 GB video is neither loaded nor hashed whole; the next run skips them
/// on size and time. Text is hashed as it streams, and only a changed file
/// is read again to chunk, line by line with long lines in pieces. Minified
/// files are recorded with no chunks.
pub(super) fn prepare(path: &Path, previous_hash: Option<&str>) -> Prepared {
    prepare_streaming(path, previous_hash).unwrap_or(Prepared::Gone)
}

fn prepare_streaming(path: &Path, previous_hash: Option<&str>) -> std::io::Result<Prepared> {
    use std::io::BufRead;
    let open = || -> std::io::Result<_> {
        Ok(std::io::BufReader::with_capacity(
            fs::LINE_PIECE_BYTES,
            std::fs::File::open(path)?,
        ))
    };
    let mut reader = open()?;
    let head = reader.fill_buf()?;
    if fs::looks_binary(head) {
        let length = std::fs::metadata(path)?.len();
        let hash = format!("binary:{length}:{}", sha256_hex(head));
        return Ok(if previous_hash == Some(hash.as_str()) {
            Prepared::Touch
        } else {
            Prepared::Replace {
                hash,
                chunks: Vec::new(),
            }
        });
    }
    let hash = stream_sha256(reader)?;
    if previous_hash == Some(hash.as_str()) {
        return Ok(Prepared::Touch);
    }

    let mut reader = open()?;
    let mut chunker = chunker::LineChunker::default();
    let mut piece = Vec::new();
    let (mut number, mut lines, mut bytes) = (0u32, 0usize, 0usize);
    let mut continuing = false;
    loop {
        let ends_line = fs::read_line_piece(&mut reader, &mut piece)?;
        if piece.is_empty() {
            break;
        }
        if !continuing {
            number = number.saturating_add(1);
            lines += 1;
        }
        continuing = !ends_line;
        bytes += piece.len();
        let text = String::from_utf8_lossy(&piece);
        chunker.push(number, text.trim_end_matches(['\n', '\r']).to_string());
    }
    let chunks = if chunker::is_minified(bytes, lines) {
        Vec::new()
    } else {
        chunker.finish()
    };
    Ok(Prepared::Replace { hash, chunks })
}

#[cfg(test)]
mod tests;
