//! Finding renames and copies among a change set's added and deleted files.
//!
//! The same method for every comparison, so a rename looks the same in a
//! branch review and in an uncommitted one:
//!
//! 1. A deleted and an added file with the same blob are an exact rename.
//! 2. The files left are compared by content. The score is git's byte-span
//!    similarity (`diffcore-delta`): each file is cut into lines of at most 64
//!    bytes, and what two files share is counted in bytes, whatever the order.
//!    Pairs at or above the threshold are matched best first, each file once.
//! 3. If copies are on, an added file still unmatched may be a copy of a
//!    modified file's old version or of any deleted file, matched the same way
//!    (a source may be copied from more than once).
//!
//! Empty files never pair (any two are equal and mean nothing), submodules
//! never pair, and a file only pairs with one of its own kind (a file with a
//! file, a symlink with a symlink). More candidates than the limit on either
//! side turns the content comparison off, which shows as deletes and adds;
//! exact matches need no contents and are always found.

use crate::limits::{SIMILARITY_BUDGET_BYTES, SIMILARITY_BYTES};
use crate::view::Entry;
use gix::ObjectId;
use lattice_core::domain::git_review::FileMode;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Git's score for identical files.
pub(crate) const MAX_SCORE: u32 = 60_000;

/// Where a pair's older side is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Source {
    /// A file deleted in the change.
    Deleted(usize),
    /// The old version of a file modified in the change (copies only).
    Modified(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Pair {
    /// Index into the added files.
    pub added: usize,
    pub source: Source,
    /// Percentage, 0-100.
    pub similarity: u8,
    pub copy: bool,
}

/// The settings, from `RenameOptions`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Settings {
    /// Percentage, 0-100.
    pub similarity: u8,
    /// Most added files, and most sources, compared by content.
    pub limit: usize,
    pub copies: bool,
}

/// An older side a new file may pair with.
#[derive(Clone, Copy)]
struct Candidate<'a> {
    source: Source,
    entry: &'a Entry,
}

/// Where a file's size and bytes come from. Either may be unavailable
/// (`None`): the file can't be read, or is too large to be worth reading.
pub(crate) trait Contents {
    fn size(&mut self, entry: &Entry) -> Option<u64>;
    fn bytes(&mut self, entry: &Entry) -> Option<Vec<u8>>;
}

/// Which renames and copies the change set holds.
pub(crate) fn detect(
    added: &[&Entry],
    deleted: &[&Entry],
    modified: &[&Entry],
    settings: Settings,
    contents: &mut dyn Contents,
) -> Vec<Pair> {
    let mut finder = Finder {
        threshold: threshold(settings.similarity),
        limit: settings.limit,
        contents,
        sizes: HashMap::new(),
        signatures: HashMap::new(),
        read_bytes: 0,
    };
    let mut pairs = Vec::new();
    let mut taken_added: HashSet<usize> = HashSet::new();
    let mut taken_deleted: HashSet<usize> = HashSet::new();
    let deleted_candidates: Vec<Candidate<'_>> = deleted
        .iter()
        .enumerate()
        .filter(|(_, entry)| pairs_at_all(entry))
        .map(|(index, entry)| Candidate {
            source: Source::Deleted(index),
            entry,
        })
        .collect();

    // 1. Exact renames: the same blob. Files that kept their name pair first,
    // so a new name can't take the source another file has the same name as.
    let deleted_by_id = by_id(&deleted_candidates);
    for same_name_only in [true, false] {
        for (index, entry) in open_added(added, &taken_added) {
            let found = exact(
                &deleted_by_id,
                &deleted_candidates,
                entry,
                same_name_only,
                |candidate| !is_taken(&taken_deleted, candidate.source),
            );
            if let Some(candidate) = found {
                if let Source::Deleted(old) = candidate.source {
                    taken_deleted.insert(old);
                }
                taken_added.insert(index);
                pairs.push(Pair {
                    added: index,
                    source: candidate.source,
                    similarity: 100,
                    copy: false,
                });
            }
        }
    }

    // 2. Renames by content, among what is left.
    let waiting = open_added(added, &taken_added);
    let left: Vec<Candidate<'_>> = deleted_candidates
        .iter()
        .filter(|candidate| !is_taken(&taken_deleted, candidate.source))
        .copied()
        .collect();
    if finder.within_limit(waiting.len(), left.len()) {
        for (index, source, similarity) in finder.match_by_content(&waiting, &left, false) {
            if let Source::Deleted(old) = source {
                taken_deleted.insert(old);
            }
            taken_added.insert(index);
            pairs.push(Pair {
                added: index,
                source,
                similarity,
                copy: false,
            });
        }
    }

    // 3. Copies of modified files, and of deleted ones (renamed or not).
    if settings.copies {
        let mut sources = deleted_candidates.clone();
        sources.extend(
            modified
                .iter()
                .enumerate()
                .filter(|(_, entry)| pairs_at_all(entry))
                .map(|(index, entry)| Candidate {
                    source: Source::Modified(index),
                    entry,
                }),
        );
        let sources_by_id = by_id(&sources);
        for (index, entry) in open_added(added, &taken_added) {
            if let Some(candidate) = exact(&sources_by_id, &sources, entry, false, |_| true) {
                taken_added.insert(index);
                pairs.push(Pair {
                    added: index,
                    source: candidate.source,
                    similarity: 100,
                    copy: true,
                });
            }
        }
        let waiting = open_added(added, &taken_added);
        if finder.within_limit(waiting.len(), sources.len()) {
            for (index, source, similarity) in finder.match_by_content(&waiting, &sources, true) {
                pairs.push(Pair {
                    added: index,
                    source,
                    similarity,
                    copy: true,
                });
            }
        }
    }
    pairs
}

/// The added files not yet paired that may pair at all, with their indexes.
fn open_added<'a>(added: &[&'a Entry], taken: &HashSet<usize>) -> Vec<(usize, &'a Entry)> {
    added
        .iter()
        .enumerate()
        .filter(|(index, entry)| !taken.contains(index) && pairs_at_all(entry))
        .map(|(index, entry)| (index, *entry))
        .collect()
}

fn is_taken(taken_deleted: &HashSet<usize>, source: Source) -> bool {
    matches!(source, Source::Deleted(index) if taken_deleted.contains(&index))
}

/// The score a pair must reach: `similarity` percent of [`MAX_SCORE`].
fn threshold(similarity: u8) -> u32 {
    u32::from(similarity.min(100)) * MAX_SCORE / 100
}

/// What kind of file an entry is, for pairing like with like.
fn class(entry: &Entry) -> u8 {
    match entry.mode {
        FileMode::Regular | FileMode::Executable => 0,
        FileMode::Symlink => 1,
        FileMode::Submodule => 2,
    }
}

/// Whether an entry may pair at all: not a submodule, not an empty file.
fn pairs_at_all(entry: &Entry) -> bool {
    entry.mode != FileMode::Submodule && !entry.id.is_empty_blob()
}

fn file_name(entry: &Entry) -> &str {
    entry.path.file_name()
}

/// Positions of the candidates that hold each blob.
fn by_id(candidates: &[Candidate<'_>]) -> HashMap<ObjectId, Vec<usize>> {
    let mut found: HashMap<ObjectId, Vec<usize>> = HashMap::new();
    for (position, candidate) in candidates.iter().enumerate() {
        found.entry(candidate.entry.id).or_default().push(position);
    }
    found
}

/// The candidate with the same blob as `entry` and the same kind of file,
/// named like it if there is one, else the first (unless `same_name_only`,
/// which leaves the file for a later look).
fn exact<'a>(
    by_id: &HashMap<ObjectId, Vec<usize>>,
    candidates: &[Candidate<'a>],
    entry: &Entry,
    same_name_only: bool,
    available: impl Fn(&Candidate<'a>) -> bool,
) -> Option<Candidate<'a>> {
    let mut first = None;
    for position in by_id.get(&entry.id)? {
        let Some(candidate) = candidates.get(*position) else {
            continue;
        };
        if !available(candidate) || class(candidate.entry) != class(entry) {
            continue;
        }
        if file_name(candidate.entry) == file_name(entry) {
            return Some(*candidate);
        }
        first.get_or_insert(*candidate);
    }
    first.filter(|_| !same_name_only)
}

const SIDE_ADDED: u8 = 0;
const SIDE_DELETED: u8 = 1;
const SIDE_MODIFIED: u8 = 2;

struct Finder<'a> {
    threshold: u32,
    limit: usize,
    contents: &'a mut dyn Contents,
    /// Sizes by (side, index), asked for once.
    sizes: HashMap<(u8, usize), Option<u64>>,
    /// Signatures by (side, index); `None` for a file that can't be compared.
    signatures: HashMap<(u8, usize), Option<Rc<Signature>>>,
    /// Bytes read so far, against [`SIMILARITY_BUDGET_BYTES`].
    read_bytes: u64,
}

impl Finder<'_> {
    /// Both sides fit the limit. A limit of zero allows no content comparison.
    fn within_limit(&self, added: usize, sources: usize) -> bool {
        added > 0 && sources > 0 && added.max(sources) <= self.limit
    }

    /// A file's size, asked for once.
    fn size(&mut self, side: u8, index: usize, entry: &Entry) -> Option<u64> {
        if let Some(found) = self.sizes.get(&(side, index)) {
            return *found;
        }
        let size = self.contents.size(entry);
        self.sizes.insert((side, index), size);
        size
    }

    /// The signature of a file, read once.
    fn signature(&mut self, side: u8, index: usize, entry: &Entry) -> Option<Rc<Signature>> {
        if let Some(found) = self.signatures.get(&(side, index)) {
            return found.clone();
        }
        let size = self.size(side, index, entry).unwrap_or(u64::MAX);
        let within_bounds = size <= SIMILARITY_BYTES
            && self.read_bytes.saturating_add(size) <= SIMILARITY_BUDGET_BYTES;
        let signature = if within_bounds {
            self.contents.bytes(entry).map(|bytes| {
                self.read_bytes = self
                    .read_bytes
                    .saturating_add(u64::try_from(bytes.len()).unwrap_or(u64::MAX));
                Rc::new(Signature::new(&bytes))
            })
        } else {
            None
        };
        self.signatures.insert((side, index), signature.clone());
        signature
    }

    /// Matches each of the `open` added files to its best source: by content,
    /// at or above the threshold, best pairs first. A source is used once
    /// unless `reuse` says copies may share it. Returns `(added index, source,
    /// percentage)`.
    fn match_by_content(
        &mut self,
        open: &[(usize, &Entry)],
        sources: &[Candidate<'_>],
        reuse: bool,
    ) -> Vec<(usize, Source, u8)> {
        // (score, same name, added index, source) of every pair that qualifies.
        let mut scored: Vec<(u32, bool, usize, Source)> = Vec::new();
        for &(added_index, new) in open {
            for candidate in sources {
                let old = candidate.entry;
                if class(old) != class(new) || old.path == new.path {
                    continue;
                }
                let (side, old_index) = match candidate.source {
                    Source::Deleted(index) => (SIDE_DELETED, index),
                    Source::Modified(index) => (SIDE_MODIFIED, index),
                };
                let old_size = self.size(side, old_index, old);
                let new_size = self.size(SIDE_ADDED, added_index, new);
                if !could_reach(old_size, new_size, self.threshold) {
                    continue;
                }
                let (Some(old_signature), Some(new_signature)) = (
                    self.signature(side, old_index, old),
                    self.signature(SIDE_ADDED, added_index, new),
                ) else {
                    continue;
                };
                let score = old_signature.similarity(&new_signature);
                if score > 0 && score >= self.threshold {
                    scored.push((
                        score,
                        file_name(old) == file_name(new),
                        added_index,
                        candidate.source,
                    ));
                }
            }
        }
        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.2.cmp(&b.2))
                .then_with(|| source_key(a.3).cmp(&source_key(b.3)))
        });
        let mut taken_added: HashSet<usize> = HashSet::new();
        let mut taken_sources: HashSet<Source> = HashSet::new();
        let mut matched = Vec::new();
        for (score, _, added_index, source) in scored {
            if taken_added.contains(&added_index) || (!reuse && taken_sources.contains(&source)) {
                continue;
            }
            taken_added.insert(added_index);
            taken_sources.insert(source);
            let percent = u8::try_from(score * 100 / MAX_SCORE).unwrap_or(100);
            matched.push((added_index, source, percent));
        }
        matched
    }
}

fn source_key(source: Source) -> (u8, usize) {
    match source {
        Source::Deleted(index) => (0, index),
        Source::Modified(index) => (1, index),
    }
}

/// Whether two files of these sizes can reach the threshold at all: if one is
/// much larger than the other, their shared bytes can't be enough. A size not
/// known can't be judged, and such a file isn't compared.
fn could_reach(old: Option<u64>, new: Option<u64>, threshold: u32) -> bool {
    let (Some(old), Some(new)) = (old, new) else {
        return false;
    };
    let (larger, smaller) = (old.max(new), old.min(new));
    let slack = larger.saturating_mul(u64::from(MAX_SCORE.saturating_sub(threshold)))
        / u64::from(MAX_SCORE);
    larger.saturating_sub(smaller) <= slack
}

/// An order-independent byte-span signature, as git's `diffcore-delta` builds
/// it: lines of at most 64 bytes, a carriage return before a line feed
/// skipped in text, hashed to one of 107,927 buckets, with the byte total per
/// bucket kept.
#[derive(Debug)]
pub(crate) struct Signature {
    /// The file's size in bytes, carriage returns included.
    size: u64,
    /// `(bucket, bytes)`, sorted by bucket.
    spans: Vec<(u32, u64)>,
}

impl Signature {
    pub(crate) fn new(data: &[u8]) -> Self {
        let binary = data.iter().take(8_000).any(|byte| *byte == 0);
        let mut counts: HashMap<u32, u64> = HashMap::new();
        let mut add = |first: u32, second: u32, len: u64| {
            let bucket = first.wrapping_add(second.wrapping_mul(0x61)) % 107_927;
            *counts.entry(bucket).or_default() += len;
        };
        let (mut first, mut second) = (0u32, 0u32);
        let mut len = 0u64;
        let mut bytes = data.iter().copied().peekable();
        while let Some(byte) = bytes.next() {
            if !binary && byte == b'\r' && bytes.peek() == Some(&b'\n') {
                continue;
            }
            let previous = first;
            first = ((first << 7) ^ (second >> 25)).wrapping_add(u32::from(byte));
            second = (second << 7) ^ (previous >> 25);
            len += 1;
            if len == 64 || byte == b'\n' {
                add(first, second, len);
                len = 0;
                first = 0;
                second = 0;
            }
        }
        if len != 0 {
            add(first, second, len);
        }
        let mut spans: Vec<(u32, u64)> = counts.into_iter().collect();
        spans.sort_unstable_by_key(|(bucket, _)| *bucket);
        Self {
            size: u64::try_from(data.len()).unwrap_or(u64::MAX),
            spans,
        }
    }

    /// `floor(shared bytes * 60,000 / larger size)`: 60,000 for the same
    /// content, 0 for nothing in common or an empty file. The size is the
    /// file's raw one, as git divides by it, though the carriage returns
    /// skipped in text are not shared bytes: CRLF text scores under 60,000
    /// even against itself, as `git diff -M` scores it. Files with the same
    /// blob never reach this; they are exact renames.
    pub(crate) fn similarity(&self, other: &Self) -> u32 {
        let larger = self.size.max(other.size);
        if larger == 0 {
            return 0;
        }
        let mut theirs = other.spans.iter();
        let mut current = theirs.next();
        let mut shared = 0u64;
        for &(bucket, mine) in &self.spans {
            while let Some(&(candidate, _)) = current {
                if candidate >= bucket {
                    break;
                }
                current = theirs.next();
            }
            let Some(&(candidate, count)) = current else {
                break;
            };
            if candidate == bucket {
                shared += mine.min(count);
                current = theirs.next();
            }
        }
        let score = u128::from(shared) * u128::from(MAX_SCORE) / u128::from(larger);
        u32::try_from(score).unwrap_or(MAX_SCORE).min(MAX_SCORE)
    }
}

#[cfg(test)]
mod tests;
