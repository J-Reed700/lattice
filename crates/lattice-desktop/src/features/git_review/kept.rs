//! Versions of files that git does not keep (design §4.6, §6.8, §7.1, §8).
//!
//! A round whose head is the staged files or the files on disk names versions
//! (blob ids) that no commit holds: the next edit overwrites them. Three things
//! need their text after that. Re-anchoring reads the version a discussion
//! was made on to say where its lines went, the comparison of two rounds
//! reads a file as an earlier round saw it, and the round's own file, shown in
//! its column, read to review it or comment on it, stays the round's when the
//! file is edited meanwhile (an agent's loop does). So each round keeps the
//! text of what it read from the index and from disk, in Lattice's own
//! database (`git_review_kept_blobs`), in the same unit of work as the round.
//!
//! A kept version is exactly the version the round recorded: the blob id is
//! its key, and what a blob id names never changes, so there is nothing to
//! version and a text kept by one round serves every later one.
//!
//! What is kept, and what is not:
//!
//! - Text, from the index or from disk, that was readable: not binary, not
//!   over [`BLOB_MAX_BYTES`], not a generated file (a lockfile's thousands of
//!   lines are not what is being compared, and would spend the room). A
//!   discussion on such a version is placed by the lines it quotes instead
//!   (design §7.1, rule 5), and a comparison of it says it was not kept.
//! - At most [`REVIEW_MAX_BYTES`] of older, unanchored comparison history for a
//!   review. Blobs belonging to the latest round, referenced by discussions, or
//!   explicitly protected (such as non-Git baseline/active blobs) are never
//!   evicted and do not count against the bound; past it the review drops
//!   versions no discussion is anchored to and no comparison of the latest
//!   round's files can use, then the oldest unanchored earlier-round versions.
//!   [`eviction_protecting`] is that rule.
//!
//! Every bound that cuts a version says so where the version is asked for: the
//! comparison of two rounds names the version it could not read and why.

use super::fingerprint::{is_kept, Sources};
use super::repository;
use super::service::GitReviewService;
use super::session::ReviewSession;
use lattice_core::application::ports::git_repository::{FileText, LineEnding};
use lattice_core::domain::git_review::{line_count, BlobId, FileChange, FileMode, ReviewId, Side};
use lattice_core::shared::Result;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The largest version kept: aligned with the single-file editor/diff text
/// ceiling (`lattice_core::domain::file_edit::MAX_TEXT_BYTES`, 2 MiB), so every
/// diffable and commentable working-tree file is kept with its round.
pub const BLOB_MAX_BYTES: u64 = lattice_core::domain::file_edit::MAX_TEXT_BYTES as u64;

/// What a review keeps of older unanchored comparison versions: 32 MiB (design
/// §6.8). Also bounds the bytes collected in a single synchronous snapshot round
/// so opening or refreshing a massive working tree cannot buffer hundreds of
/// megabytes in memory or hold the SQLite write lock across huge blob inserts.
pub const REVIEW_MAX_BYTES: u64 = 32 * 1024 * 1024;

/// Interactive latency guard: the wall-clock time a synchronous round spends
/// reading working-tree versions to keep, matching the round's line-stats budget.
pub const READ_BUDGET: Duration = Duration::from_secs(2);

/// Physical RAM and SQLite write-transaction batch buffer for streaming
/// non-Git folder text blobs (4 MiB). Keeps peak memory and per-transaction
/// WAL growth bounded regardless of total folder size without imposing an
/// arbitrary cap on total baseline or active blobs.
pub const FOLDER_BATCH_BYTES: u64 = 4 * 1024 * 1024;

/// The bounds on what is kept. A value, so a test can make the room small.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeptLimits {
    pub blob_bytes: u64,
    pub review_bytes: u64,
    pub read_budget: Duration,
    pub folder_batch_bytes: u64,
}

impl Default for KeptLimits {
    fn default() -> Self {
        Self {
            blob_bytes: BLOB_MAX_BYTES,
            review_bytes: REVIEW_MAX_BYTES,
            read_budget: READ_BUDGET,
            folder_batch_bytes: FOLDER_BATCH_BYTES,
        }
    }
}

/// One version to keep: the text a blob id names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeptBlob {
    pub id: BlobId,
    pub text: String,
}

/// What a round writes with itself: the versions it read, and the most a
/// review may hold once they are in.
#[derive(Debug, Clone, Copy)]
pub struct Keep<'a> {
    pub blobs: &'a [KeptBlob],
    pub review_bytes: u64,
}

#[cfg(test)]
impl Keep<'static> {
    /// A round that has nothing to keep (its sides are commits).
    pub const NOTHING: Self = Self {
        blobs: &[],
        review_bytes: REVIEW_MAX_BYTES,
    };
}

/// The texts of versions a review kept, by blob id.
#[derive(Debug, Clone, Default)]
pub struct KeptTexts {
    texts: HashMap<BlobId, Arc<str>>,
}

impl KeptTexts {
    pub fn insert(&mut self, id: BlobId, text: String) {
        self.texts.insert(id, Arc::from(text));
    }

    pub fn is_empty(&self) -> bool {
        self.texts.is_empty()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.texts.len()
    }

    pub fn text(&self, id: &BlobId) -> Option<&str> {
        self.texts.get(id).map(|text| &**text)
    }

    /// The version as the repository port would give it back, so a kept one
    /// is shown and diffed like any other.
    pub fn file_text(&self, id: &BlobId) -> Option<FileText> {
        let text = self.text(id)?;
        Some(FileText {
            id: id.clone(),
            text: Some(text.to_owned()),
            binary: false,
            too_large: false,
            // What was not UTF-8 was decoded with replacement characters.
            lossy: text.contains('\u{FFFD}'),
            line_ending: line_ending(text),
            line_count: line_count(text),
            size: u64::try_from(text.len()).unwrap_or(u64::MAX),
        })
    }
}

fn line_ending(text: &str) -> LineEnding {
    let crlf = text.matches("\r\n").count();
    if crlf == 0 {
        LineEnding::Lf
    } else if crlf == text.matches('\n').count() {
        LineEnding::CrLf
    } else {
        LineEnding::Mixed
    }
}

/// One kept version, as the review's bound weighs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    pub blob: BlobId,
    pub size: u64,
    pub kept_at: i64,
    /// A discussion is anchored to this version.
    pub anchored: bool,
    /// Listed by the latest round itself.
    pub latest: bool,
    /// Some round listed it as a version of a file the latest round lists, so
    /// comparing that file with the latest round can use it.
    pub needed: bool,
}

/// The versions a review drops, in the order it drops them, so that evictable
/// unanchored earlier-round versions fit in `cap` bytes.
#[cfg(test)]
pub fn eviction(held: &[Held], cap: u64) -> Vec<BlobId> {
    eviction_protecting(held, &HashSet::new(), cap)
}

/// Drops versions in priority order so that evictable earlier-round versions
/// kept by a review fit in `cap` bytes.
///
/// Versions belonging to the latest snapshot (`version.latest`), referenced by
/// discussions (`version.anchored`), or listed in `protected` (such as the
/// active round and Round 1 baseline of a non-Git review, whose content has no
/// Git object database fallback) are never evicted and do not count against
/// `cap`, so intermediate rounds retain their full `cap` budget even on large
/// folders or reviews with many anchored discussions.
///
/// Unneeded non-protected versions go immediately; if evictable bytes still
/// exceed `cap`, the oldest evictable versions go first.
pub fn eviction_protecting(held: &[Held], protected: &HashSet<BlobId>, cap: u64) -> Vec<BlobId> {
    let is_protected =
        |version: &Held| version.latest || version.anchored || protected.contains(&version.blob);
    let mut dropped: Vec<BlobId> = held
        .iter()
        .filter(|version| !is_protected(version) && !version.needed)
        .map(|version| version.blob.clone())
        .collect();
    let mut evictable: Vec<&Held> = held
        .iter()
        .filter(|version| !is_protected(version) && version.needed)
        .collect();
    let mut total = evictable
        .iter()
        .fold(0u64, |total, version| total.saturating_add(version.size));
    evictable.sort_by(|a, b| (a.kept_at, a.blob.as_str()).cmp(&(b.kept_at, b.blob.as_str())));
    for version in evictable {
        if total <= cap {
            break;
        }
        total = total.saturating_sub(version.size);
        dropped.push(version.blob.clone());
    }
    dropped
}

/// The versions of `files` that `sources` reads from the index or from disk,
/// as texts to keep. Each is read the way the round reads it, so a version
/// that has changed since the round listed its files is not kept as the
/// round's. Bounded by `limits.blob_bytes` per file, `limits.review_bytes`
/// total bytes collected for the round, and `limits.read_budget` wall-clock
/// time so opening or refreshing a large working tree stays responsive.
pub fn collect(
    session: &ReviewSession,
    sources: &Sources,
    files: &[FileChange],
    limits: &KeptLimits,
) -> Vec<KeptBlob> {
    let started = Instant::now();
    let mut blobs: Vec<KeptBlob> = Vec::new();
    let mut total: u64 = 0;
    let mut left_out: u32 = 0;
    let mut seen: HashSet<BlobId> = HashSet::new();
    for file in files {
        if file.generated.is_some() || file.binary || is_submodule(file) {
            continue;
        }
        for side in [Side::Head, Side::Base] {
            let tree = match side {
                Side::Base => &sources.base,
                Side::Head => &sources.head,
            };
            if is_kept(tree) {
                continue;
            }
            let Some(version) = file.blob_on(side) else {
                continue;
            };
            if !seen.insert(version.id.clone()) {
                continue;
            }
            let too_large = version.size.is_some_and(|size| size > limits.blob_bytes);
            let out_of_room =
                total >= limits.review_bytes || started.elapsed() >= limits.read_budget;
            if too_large || out_of_room {
                left_out = left_out.saturating_add(1);
                continue;
            }
            match session.side_text(tree, file, side) {
                Some(text) if len(&text) <= limits.blob_bytes => {
                    total = total.saturating_add(len(&text));
                    blobs.push(KeptBlob {
                        id: version.id.clone(),
                        text,
                    });
                }
                Some(_) => left_out = left_out.saturating_add(1),
                // Binary, unreadable, or changed since the round listed it.
                None => {}
            }
        }
    }
    if left_out > 0 {
        tracing::debug!(
            left_out,
            "A round left versions of its files out of what it keeps"
        );
    }
    blobs
}

fn len(text: &str) -> u64 {
    u64::try_from(text.len()).unwrap_or(u64::MAX)
}

fn is_submodule(file: &FileChange) -> bool {
    [&file.old, &file.new]
        .into_iter()
        .flatten()
        .any(|blob| blob.mode == FileMode::Submodule)
}

impl GitReviewService {
    /// The same service with other bounds on what a review keeps.
    #[cfg(test)]
    pub fn with_kept_limits(mut self, limits: KeptLimits) -> Self {
        self.kept_limits = limits;
        self
    }

    /// `session`, reading from the review's kept versions of `ids` where the
    /// staged files or the files on disk can no longer give them.
    pub(super) async fn session_keeping(
        &self,
        session: &Arc<ReviewSession>,
        review: &ReviewId,
        ids: &[BlobId],
    ) -> Result<Arc<ReviewSession>> {
        let kept = repository::kept_texts(&self.database, review, ids).await?;
        Ok(if kept.is_empty() {
            Arc::clone(session)
        } else {
            Arc::new(session.with_kept(kept))
        })
    }

    /// `session`, able to read `file` as the round `sources` describe it
    /// recorded it. A side that is a commit needs nothing: git has it. A side
    /// that is the staged files or the files on disk is read from the review's
    /// kept version, so an edit made since (an agent's loop, the person) does
    /// not make the round's own version unreadable.
    pub(super) async fn session_reading(
        &self,
        session: &Arc<ReviewSession>,
        review: &ReviewId,
        sources: &Sources,
        file: &FileChange,
    ) -> Result<Arc<ReviewSession>> {
        if sources.are_kept() {
            return Ok(Arc::clone(session));
        }
        let versions: Vec<BlobId> = [file.old.as_ref(), file.new.as_ref()]
            .into_iter()
            .flatten()
            .map(|blob| blob.id.clone())
            .collect();
        self.session_keeping(session, review, &versions).await
    }
}

#[cfg(test)]
#[path = "kept_tests.rs"]
mod tests;
