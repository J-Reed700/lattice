//! The diffs of recent files, kept so scrolling back to a column does not
//! read and diff its file again (design §6.8: 64 MiB, least recently used
//! out first).
//!
//! Keyed by the two blobs, the options and what the path's attributes say of
//! the file (binary, LFS), so it holds only what can never go stale: a blob's
//! text does not change. A side read from the index or the files on disk has
//! no blob git keeps, and is never cached.

use lattice_core::application::ports::git_repository::FileText;
use lattice_core::domain::git_review::{BlobId, DiffOptions, TextDiff};
use lru::LruCache;
use parking_lot::Mutex;
use std::sync::Arc;

/// Counted against the budget beside an entry's text, so a stream of binary
/// files, which have none, still ends in evictions.
const ENTRY_OVERHEAD: usize = 512;

/// One file's two versions as read and the diff between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    /// `None` when the file has no such version.
    pub base: Option<FileText>,
    pub head: Option<FileText>,
    /// Tracked by Git LFS.
    pub lfs: bool,
    /// Empty when a side is binary or too large to read.
    pub diff: TextDiff,
}

impl FileDiff {
    /// What the entry weighs: the text of both sides, in bytes.
    fn weight(&self) -> usize {
        let text = |side: &Option<FileText>| {
            side.as_ref()
                .and_then(|side| side.text.as_ref())
                .map_or(0, String::len)
        };
        text(&self.base)
            .saturating_add(text(&self.head))
            .saturating_add(ENTRY_OVERHEAD)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiffKey {
    pub old: Option<BlobId>,
    pub new: Option<BlobId>,
    pub options: DiffOptions,
    /// Read with the extended limit ("Load anyway"), which can succeed where
    /// the default read said "too large".
    pub extended: bool,
    /// The file is not text by its path's attributes: the same blobs under
    /// another path may be.
    pub binary: bool,
    /// The file's path is tracked by Git LFS, which the entry reports: the
    /// same blobs under another path (or in another repository, the cache
    /// being shared) may not be.
    pub lfs: bool,
}

struct State {
    entries: LruCache<DiffKey, Arc<FileDiff>>,
    bytes: usize,
}

/// A least-recently-used cache bounded by the text it holds.
pub struct DiffCache {
    state: Mutex<State>,
    capacity: usize,
}

impl DiffCache {
    /// 64 MiB of text.
    pub const DEFAULT_CAPACITY: usize = 64 * 1024 * 1024;

    pub fn new(capacity: usize) -> Self {
        Self {
            state: Mutex::new(State {
                entries: LruCache::unbounded(),
                bytes: 0,
            }),
            capacity,
        }
    }

    pub fn get(&self, key: &DiffKey) -> Option<Arc<FileDiff>> {
        self.state.lock().entries.get(key).cloned()
    }

    /// Keeps `value`, evicting the least recently used until the budget
    /// holds. A value that alone exceeds the budget is not kept.
    pub fn insert(&self, key: DiffKey, value: Arc<FileDiff>) {
        let weight = value.weight();
        if weight > self.capacity {
            return;
        }
        let mut state = self.state.lock();
        if let Some(replaced) = state.entries.put(key, value) {
            state.bytes = state.bytes.saturating_sub(replaced.weight());
        }
        state.bytes = state.bytes.saturating_add(weight);
        while state.bytes > self.capacity {
            let Some((_, evicted)) = state.entries.pop_lru() else {
                break;
            };
            state.bytes = state.bytes.saturating_sub(evicted.weight());
        }
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.state.lock().bytes
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.state.lock().entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_core::application::ports::git_repository::LineEnding;

    /// A distinct key per seed: the seed's code point as a 40-digit hex id.
    fn key(seed: char) -> DiffKey {
        DiffKey {
            old: None,
            new: Some(BlobId::parse(&format!("{:040x}", u32::from(seed))).unwrap()),
            options: DiffOptions::default(),
            extended: false,
            binary: false,
            lfs: false,
        }
    }

    fn diff_of(text_bytes: usize) -> Arc<FileDiff> {
        Arc::new(FileDiff {
            base: None,
            head: Some(FileText {
                id: BlobId::parse(&"c".repeat(40)).unwrap(),
                text: Some("x".repeat(text_bytes)),
                binary: false,
                too_large: false,
                lossy: false,
                line_ending: LineEnding::Lf,
                line_count: 1,
                size: text_bytes as u64,
            }),
            lfs: false,
            diff: TextDiff::default(),
        })
    }

    #[test]
    fn a_kept_diff_is_served_again() {
        let cache = DiffCache::new(10_000);
        assert!(cache.get(&key('a')).is_none());
        cache.insert(key('a'), diff_of(100));
        assert_eq!(cache.get(&key('a')).unwrap().weight(), 100 + ENTRY_OVERHEAD);
    }

    #[test]
    fn the_least_recently_used_goes_first_and_the_budget_holds() {
        let budget = 3 * (1_000 + ENTRY_OVERHEAD);
        let cache = DiffCache::new(budget);
        cache.insert(key('a'), diff_of(1_000));
        cache.insert(key('b'), diff_of(1_000));
        cache.insert(key('c'), diff_of(1_000));
        // Reading `a` makes `b` the least recently used.
        assert!(cache.get(&key('a')).is_some());
        cache.insert(key('d'), diff_of(1_000));
        assert!(cache.get(&key('b')).is_none());
        assert!(cache.get(&key('a')).is_some());
        assert!(cache.get(&key('c')).is_some());
        assert!(cache.get(&key('d')).is_some());
        assert!(cache.bytes() <= budget);
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn a_diff_larger_than_the_budget_is_not_kept() {
        let cache = DiffCache::new(1_000);
        cache.insert(key('a'), diff_of(2_000));
        assert!(cache.get(&key('a')).is_none());
        assert_eq!(cache.bytes(), 0);
    }

    #[test]
    fn keeping_a_key_again_replaces_it_without_double_counting() {
        let cache = DiffCache::new(10_000);
        cache.insert(key('a'), diff_of(1_000));
        cache.insert(key('a'), diff_of(200));
        assert_eq!(cache.len(), 1);
        assert_eq!(cache.bytes(), 200 + ENTRY_OVERHEAD);
    }

    #[test]
    fn a_stream_of_files_with_no_text_still_ends_in_evictions() {
        let cache = DiffCache::new(10 * ENTRY_OVERHEAD);
        for seed in "abcdefghijklmnopqrst".chars() {
            cache.insert(
                key(seed),
                Arc::new(FileDiff {
                    base: None,
                    head: None,
                    lfs: false,
                    diff: TextDiff::default(),
                }),
            );
        }
        assert_eq!(cache.len(), 10);
    }

    #[test]
    fn the_extended_read_and_an_lfs_path_are_different_entries() {
        let cache = DiffCache::new(10_000);
        cache.insert(key('a'), diff_of(10));
        let extended = DiffKey {
            extended: true,
            ..key('a')
        };
        assert!(cache.get(&extended).is_none());
        let tracked = DiffKey {
            lfs: true,
            ..key('a')
        };
        assert!(cache.get(&tracked).is_none());
    }
}
