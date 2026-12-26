//! Search cursor parsing, stable BM25 score mapping, and byte-budgeted LRU
//! snapshot caching for [`super::ExplorerCorpusAdapter`].

use super::super::index::search::join_relative;
use super::{basename, strip_offset};
use lattice_core::application::contracts::corpus::CorpusSearchHitDto;
use lattice_core::domain::corpus::{CorpusSearchMatchKind, CorpusSourceId};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::{AppError, Result};
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Documented RAM ceiling for cached open-folder hybrid search sessions.
/// Each entry holds only `(passage_id, score)` pairs (16 bytes per hit, zero
/// passage text), so 4 MiB comfortably holds dozens of concurrent deep-paging
/// sessions while strictly bounding memory regardless of query count.
pub(super) const MAX_CACHE_BYTES: usize = 4 * 1024 * 1024;

/// Idle lifetime of a cached open-folder hybrid search session (sliding TTL,
/// refreshed on every page access and window growth). Expiry is enforced
/// lazily on cache lookup/insert/grow while total retained RAM is always
/// hard-bounded by [`MAX_CACHE_BYTES`].
pub(super) const SNAPSHOT_TTL: Duration = Duration::from_secs(300);

/// Initial hybrid ranking window expressed in pages: fetches 4 pages ahead on
/// page 1 to amortize hybrid ranking across initial scrolling without eagerly
/// scoring the entire index up to `max_search_top_k`.
pub(super) const INITIAL_HYBRID_WINDOW_PAGES: usize = 4;

/// Consistent user-facing error returned whenever an `h:<id>:<offset>` search
/// cursor refers to an expired, evicted, or closed hybrid search session.
pub(super) const SESSION_EXPIRED_MESSAGE: &str =
    "Search session expired. Restart the search to continue.";

struct CachedHybridSnapshot {
    snapshot_id: u64,
    source_id: CorpusSourceId,
    query: String,
    path_prefix: String,
    ranked: Vec<(i64, f32)>,
    fetched_window: usize,
    exhausted: bool,
    truncated: bool,
    last_accessed: Instant,
    estimated_bytes: usize,
}

impl CachedHybridSnapshot {
    fn compute_bytes(&self) -> usize {
        std::mem::size_of::<Self>()
            .saturating_add(self.source_id.as_str().len())
            .saturating_add(self.query.capacity())
            .saturating_add(self.path_prefix.capacity())
            .saturating_add(
                self.ranked
                    .capacity()
                    .saturating_mul(std::mem::size_of::<(i64, f32)>()),
            )
    }
}

pub(super) struct HybridSearchSnapshotCache {
    next_id: u64,
    max_bytes: usize,
    total_bytes: usize,
    /// Ordered from least-recently-used (front) to most-recently-used (back).
    entries: VecDeque<CachedHybridSnapshot>,
}

impl Default for HybridSearchSnapshotCache {
    fn default() -> Self {
        Self::with_max_bytes(MAX_CACHE_BYTES)
    }
}

pub(super) enum SnapshotLookup {
    Hit {
        slice: Vec<(i64, f32)>,
        ranked_len: usize,
        fetched_window: usize,
        exhausted: bool,
        truncated: bool,
    },
    Mismatch,
    Miss,
}

pub(super) enum SnapshotIdsLookup {
    Hit(HashSet<i64>),
    Mismatch,
    Miss,
}

pub(super) enum InsertOutcome {
    Cached(u64),
    Oversized(Vec<(i64, f32)>),
}

impl HybridSearchSnapshotCache {
    pub(super) fn with_max_bytes(max_bytes: usize) -> Self {
        Self {
            next_id: 0,
            max_bytes,
            total_bytes: 0,
            entries: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub(super) fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    fn evict_expired(&mut self, now: Instant) {
        let mut removed_bytes = 0usize;
        self.entries.retain(|entry| {
            let keep = now.saturating_duration_since(entry.last_accessed) < SNAPSHOT_TTL;
            if !keep {
                removed_bytes = removed_bytes.saturating_add(entry.estimated_bytes);
            }
            keep
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
    }

    fn evict_lru_to_fit(&mut self, incoming_bytes: usize) {
        while self.total_bytes.saturating_add(incoming_bytes) > self.max_bytes {
            let Some(evicted) = self.entries.pop_front() else {
                break;
            };
            self.total_bytes = self.total_bytes.saturating_sub(evicted.estimated_bytes);
        }
    }

    /// Validates whether `snapshot_id` exists and matches `(source_id, query, path_prefix)`
    /// without mutating LRU order or advancing offsets.
    pub(super) fn validate(
        &mut self,
        snapshot_id: u64,
        source_id: &CorpusSourceId,
        query: &str,
        path_prefix: &str,
        now: Instant,
    ) -> SnapshotLookup {
        if snapshot_id == 0 || snapshot_id > self.next_id {
            return SnapshotLookup::Mismatch;
        }
        self.evict_expired(now);
        let Some(entry) = self
            .entries
            .iter()
            .find(|entry| entry.snapshot_id == snapshot_id)
        else {
            return SnapshotLookup::Miss;
        };
        if entry.source_id != *source_id || entry.query != query || entry.path_prefix != path_prefix
        {
            return SnapshotLookup::Mismatch;
        }
        SnapshotLookup::Hit {
            slice: Vec::new(),
            ranked_len: entry.ranked.len(),
            fetched_window: entry.fetched_window,
            exhausted: entry.exhausted,
            truncated: entry.truncated,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn lookup(
        &mut self,
        snapshot_id: u64,
        source_id: &CorpusSourceId,
        query: &str,
        path_prefix: &str,
        offset: usize,
        count: usize,
        now: Instant,
    ) -> SnapshotLookup {
        if snapshot_id == 0 || snapshot_id > self.next_id {
            return SnapshotLookup::Mismatch;
        }
        self.evict_expired(now);
        let Some(pos) = self
            .entries
            .iter()
            .position(|entry| entry.snapshot_id == snapshot_id)
        else {
            return SnapshotLookup::Miss;
        };
        let Some(entry) = self.entries.get(pos) else {
            return SnapshotLookup::Miss;
        };
        if entry.source_id != *source_id || entry.query != query || entry.path_prefix != path_prefix
        {
            return SnapshotLookup::Mismatch;
        }
        let Some(mut entry) = self.entries.remove(pos) else {
            return SnapshotLookup::Miss;
        };
        entry.last_accessed = now;
        let ranked_len = entry.ranked.len();
        let start = offset.min(ranked_len);
        let end = start.saturating_add(count).min(ranked_len);
        let slice = entry.ranked.get(start..end).unwrap_or_default().to_vec();
        let fetched_window = entry.fetched_window;
        let exhausted = entry.exhausted;
        let truncated = entry.truncated;
        self.entries.push_back(entry);
        SnapshotLookup::Hit {
            slice,
            ranked_len,
            fetched_window,
            exhausted,
            truncated,
        }
    }

    /// Returns the set of passage IDs already materialized in `snapshot_id`
    /// (refreshing its sliding TTL & LRU position) so FTS5 continuation past
    /// `max_search_top_k` can skip already-served hybrid hits without skipping
    /// or duplicating lexical hits.
    pub(super) fn seen_ids(
        &mut self,
        snapshot_id: u64,
        source_id: &CorpusSourceId,
        query: &str,
        path_prefix: &str,
        now: Instant,
    ) -> SnapshotIdsLookup {
        if snapshot_id == 0 || snapshot_id > self.next_id {
            return SnapshotIdsLookup::Mismatch;
        }
        self.evict_expired(now);
        let Some(pos) = self
            .entries
            .iter()
            .position(|entry| entry.snapshot_id == snapshot_id)
        else {
            return SnapshotIdsLookup::Miss;
        };
        let Some(entry) = self.entries.get(pos) else {
            return SnapshotIdsLookup::Miss;
        };
        if entry.source_id != *source_id || entry.query != query || entry.path_prefix != path_prefix
        {
            return SnapshotIdsLookup::Mismatch;
        }
        let Some(mut entry) = self.entries.remove(pos) else {
            return SnapshotIdsLookup::Miss;
        };
        entry.last_accessed = now;
        let ids: HashSet<i64> = entry.ranked.iter().map(|(id, _)| *id).collect();
        self.entries.push_back(entry);
        SnapshotIdsLookup::Hit(ids)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn insert(
        &mut self,
        source_id: CorpusSourceId,
        mut query: String,
        mut path_prefix: String,
        mut ranked: Vec<(i64, f32)>,
        fetched_window: usize,
        exhausted: bool,
        truncated: bool,
        now: Instant,
    ) -> InsertOutcome {
        self.evict_expired(now);
        query.shrink_to_fit();
        path_prefix.shrink_to_fit();
        ranked.shrink_to_fit();
        let mut entry = CachedHybridSnapshot {
            snapshot_id: 0,
            source_id,
            query,
            path_prefix,
            ranked,
            fetched_window,
            exhausted,
            truncated,
            last_accessed: now,
            estimated_bytes: 0,
        };
        entry.estimated_bytes = entry.compute_bytes();
        if entry.estimated_bytes > self.max_bytes {
            return InsertOutcome::Oversized(entry.ranked);
        }
        self.next_id = self.next_id.saturating_add(1);
        let snapshot_id = self.next_id;
        entry.snapshot_id = snapshot_id;
        self.evict_lru_to_fit(entry.estimated_bytes);
        self.total_bytes = self.total_bytes.saturating_add(entry.estimated_bytes);
        self.entries.push_back(entry);
        InsertOutcome::Cached(snapshot_id)
    }

    /// Grows an existing snapshot in-place under the same `snapshot_id`,
    /// appending ONLY unseen `(passage_id, score)` pairs in ranked order so
    /// already-viewed pages keep their exact rank, order, and scores.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn grow(
        &mut self,
        snapshot_id: u64,
        source_id: &CorpusSourceId,
        query: &str,
        path_prefix: &str,
        fresh_ranked: Vec<(i64, f32)>,
        fetched_window: usize,
        exhausted: bool,
        truncated: bool,
        now: Instant,
    ) -> bool {
        self.evict_expired(now);
        let Some(pos) = self
            .entries
            .iter()
            .position(|entry| entry.snapshot_id == snapshot_id)
        else {
            return false;
        };
        let Some(existing_entry) = self.entries.get(pos) else {
            return false;
        };
        if existing_entry.source_id != *source_id
            || existing_entry.query != query
            || existing_entry.path_prefix != path_prefix
        {
            return false;
        }
        let Some(mut entry) = self.entries.remove(pos) else {
            return false;
        };
        self.total_bytes = self.total_bytes.saturating_sub(entry.estimated_bytes);

        let mut seen: HashSet<i64> = entry.ranked.iter().map(|(id, _)| *id).collect();
        for (id, score) in fresh_ranked {
            if seen.insert(id) {
                entry.ranked.push((id, score));
            }
        }
        entry.fetched_window = fetched_window;
        entry.exhausted = exhausted;
        entry.truncated = truncated;
        entry.last_accessed = now;
        entry.estimated_bytes = entry.compute_bytes();

        if entry.estimated_bytes > self.max_bytes {
            return false;
        }
        self.evict_lru_to_fit(entry.estimated_bytes);
        self.total_bytes = self.total_bytes.saturating_add(entry.estimated_bytes);
        self.entries.push_back(entry);
        true
    }
}

/// Page-independent monotonic mapping from SQLite FTS5 `bm25` (where more
/// negative values are better matches) to `(0, 1]`/`[0, 1]` so scores never
/// jump or re-normalize across page slices.
pub(super) fn stable_bm25_score(bm25: f64) -> f32 {
    let raw = (-bm25).max(0.0);
    if !raw.is_finite() {
        1.0
    } else {
        (raw / (1.0 + raw)) as f32
    }
}

pub(super) enum SearchCursor<'a> {
    Path(Option<&'a str>),
    ContentStart,
    Fts(u32),
    HybridSnapshot { snapshot_id: u64, offset: usize },
    HybridFtsContinuation { snapshot_id: u64, fts_offset: u32 },
}

pub(super) fn parse_search_cursor(cursor: Option<&str>) -> Result<SearchCursor<'_>> {
    match cursor {
        None => Ok(SearchCursor::Path(None)),
        Some(raw) => {
            if let Some(rel_key) = raw.strip_prefix("p:") {
                let key = (!rel_key.is_empty()).then_some(rel_key);
                Ok(SearchCursor::Path(key))
            } else if raw == "c:0" {
                Ok(SearchCursor::ContentStart)
            } else if let Some(rest) = raw.strip_prefix("f:") {
                let offset = rest
                    .parse::<u32>()
                    .map_err(|_| AppError::InvalidInput(format!("Invalid search cursor: {raw}")))?;
                Ok(SearchCursor::Fts(offset))
            } else if let Some(rest) = raw.strip_prefix("h:") {
                let (id_str, off_str) = rest.split_once(':').ok_or_else(|| {
                    AppError::InvalidInput(format!("Invalid search cursor: {raw}"))
                })?;
                let snapshot_id = id_str
                    .parse::<u64>()
                    .map_err(|_| AppError::InvalidInput(format!("Invalid search cursor: {raw}")))?;
                let offset = off_str
                    .parse::<usize>()
                    .map_err(|_| AppError::InvalidInput(format!("Invalid search cursor: {raw}")))?;
                Ok(SearchCursor::HybridSnapshot {
                    snapshot_id,
                    offset,
                })
            } else if let Some(rest) = raw.strip_prefix("hf:") {
                let (id_str, off_str) = rest.split_once(':').ok_or_else(|| {
                    AppError::InvalidInput(format!("Invalid search cursor: {raw}"))
                })?;
                let snapshot_id = id_str
                    .parse::<u64>()
                    .map_err(|_| AppError::InvalidInput(format!("Invalid search cursor: {raw}")))?;
                let fts_offset = off_str
                    .parse::<u32>()
                    .map_err(|_| AppError::InvalidInput(format!("Invalid search cursor: {raw}")))?;
                Ok(SearchCursor::HybridFtsContinuation {
                    snapshot_id,
                    fts_offset,
                })
            } else {
                Err(AppError::InvalidInput(format!(
                    "Invalid search cursor: {raw}"
                )))
            }
        }
    }
}

pub(super) fn map_path_cursor_in(offset: &str, rel_key: Option<&str>) -> Option<String> {
    let rel_key = rel_key?;
    if offset.is_empty() {
        Some(rel_key.to_string())
    } else {
        Some(join_relative(offset, rel_key))
    }
}

pub(super) fn map_path_cursor_out(offset: &str, cursor: Option<String>) -> Option<String> {
    let key = cursor?;
    strip_offset(offset, &key).map(|rel| format!("p:{rel}"))
}

pub(super) fn path_hit(source_id: &CorpusSourceId, path: String) -> CorpusSearchHitDto {
    let name = basename(&path);
    let language = language_for(&path);
    CorpusSearchHitDto {
        source_id: source_id.clone(),
        path: path.clone(),
        name,
        language,
        start_line: None,
        end_line: None,
        snippet: path,
        score: 0.5,
        match_kind: CorpusSearchMatchKind::Path,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(key: &str) -> CorpusSourceId {
        CorpusSourceId::new("explorer", key).unwrap()
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_cached(
        cache: &mut HybridSearchSnapshotCache,
        source_id: CorpusSourceId,
        query: &str,
        path_prefix: &str,
        ranked: Vec<(i64, f32)>,
        fetched_window: usize,
        exhausted: bool,
        truncated: bool,
        now: Instant,
    ) -> u64 {
        match cache.insert(
            source_id,
            query.to_string(),
            path_prefix.to_string(),
            ranked,
            fetched_window,
            exhausted,
            truncated,
            now,
        ) {
            InsertOutcome::Cached(id) => id,
            InsertOutcome::Oversized(_) => panic!("expected entry to fit cache budget"),
        }
    }

    #[test]
    fn insert_lookup_and_sliding_ttl_refresh() {
        let mut cache = HybridSearchSnapshotCache::default();
        let src = source("repo1");
        let t0 = Instant::now();
        let id = insert_cached(
            &mut cache,
            src.clone(),
            "auth",
            "src",
            vec![(1, 0.9), (2, 0.8), (3, 0.7)],
            4,
            true,
            false,
            t0,
        );

        // Accessing at t = 250s refreshes the 300s sliding TTL.
        let t250 = t0 + Duration::from_secs(250);
        match cache.lookup(id, &src, "auth", "src", 0, 2, t250) {
            SnapshotLookup::Hit {
                slice,
                ranked_len,
                fetched_window,
                exhausted,
                truncated,
            } => {
                assert_eq!(slice, vec![(1, 0.9), (2, 0.8)]);
                assert_eq!(ranked_len, 3);
                assert_eq!(fetched_window, 4);
                assert!(exhausted);
                assert!(!truncated);
            }
            _ => panic!("expected Hit at t=250s"),
        }

        // Still alive at t = 500s (only 250s since last access at t = 250s).
        let t500 = t0 + Duration::from_secs(500);
        match cache.lookup(id, &src, "auth", "src", 2, 2, t500) {
            SnapshotLookup::Hit { slice, .. } => assert_eq!(slice, vec![(3, 0.7)]),
            _ => panic!("expected Hit at t=500s due to sliding TTL"),
        }

        // Expires once idle for >= 300s after t = 500s (e.g. t = 801s), and also
        // verify a fresh entry accessed at t = 250s expires at t = 560s when not touched again.
        let id2 = insert_cached(
            &mut cache,
            src.clone(),
            "idle",
            "",
            vec![(10, 0.5)],
            4,
            true,
            false,
            t0,
        );
        assert!(matches!(
            cache.lookup(id2, &src, "idle", "", 0, 1, t250),
            SnapshotLookup::Hit { .. }
        ));
        let t560 = t0 + Duration::from_secs(560);
        assert!(matches!(
            cache.lookup(id2, &src, "idle", "", 0, 1, t560),
            SnapshotLookup::Miss
        ));
    }

    #[test]
    fn lookup_rejects_mismatched_scope_query_prefix_and_unknown_or_zero_id() {
        let mut cache = HybridSearchSnapshotCache::default();
        let src1 = source("repo1");
        let src2 = source("repo2");
        let now = Instant::now();

        assert!(matches!(
            cache.lookup(0, &src1, "auth", "", 0, 1, now),
            SnapshotLookup::Mismatch
        ));
        assert!(matches!(
            cache.lookup(99, &src1, "auth", "", 0, 1, now),
            SnapshotLookup::Mismatch
        ));

        let id = insert_cached(
            &mut cache,
            src1.clone(),
            "auth",
            "src",
            vec![(1, 0.9)],
            4,
            true,
            false,
            now,
        );

        assert!(matches!(
            cache.lookup(id, &src2, "auth", "src", 0, 1, now),
            SnapshotLookup::Mismatch
        ));
        assert!(matches!(
            cache.lookup(id, &src1, "other", "src", 0, 1, now),
            SnapshotLookup::Mismatch
        ));
        assert!(matches!(
            cache.lookup(id, &src1, "auth", "lib", 0, 1, now),
            SnapshotLookup::Mismatch
        ));
        assert!(matches!(
            cache.lookup(id, &src1, "auth", "src", 0, 1, now),
            SnapshotLookup::Hit { .. }
        ));
    }

    #[test]
    fn byte_budget_lru_evicts_oldest_and_promotes_recently_accessed() {
        // Measure one representative entry's exact byte footprint so the budget
        // deterministically fits two entries and evicts the LRU on the third.
        let mut probe = HybridSearchSnapshotCache::default();
        let src = source("repo1");
        let now = Instant::now();
        let sample_ranked = || vec![(1, 0.9), (2, 0.8), (3, 0.7), (4, 0.6)];
        let _ = insert_cached(
            &mut probe,
            src.clone(),
            "q1",
            "",
            sample_ranked(),
            4,
            true,
            false,
            now,
        );
        let one_entry_bytes = probe.total_bytes();
        let budget = one_entry_bytes * 2 + 16;

        let mut cache = HybridSearchSnapshotCache::with_max_bytes(budget);
        let id1 = insert_cached(
            &mut cache,
            src.clone(),
            "q1",
            "",
            sample_ranked(),
            4,
            true,
            false,
            now,
        );
        let id2 = insert_cached(
            &mut cache,
            src.clone(),
            "q2",
            "",
            sample_ranked(),
            4,
            true,
            false,
            now,
        );
        assert!(cache.total_bytes() <= budget);

        // Touch id1 so id2 becomes least-recently-used.
        assert!(matches!(
            cache.lookup(id1, &src, "q1", "", 0, 1, now + Duration::from_secs(1)),
            SnapshotLookup::Hit { .. }
        ));

        // Insert id3: id2 (LRU) must be evicted while id1 and id3 remain within budget.
        let id3 = insert_cached(
            &mut cache,
            src.clone(),
            "q3",
            "",
            sample_ranked(),
            4,
            true,
            false,
            now + Duration::from_secs(2),
        );
        assert!(cache.total_bytes() <= budget);
        assert!(matches!(
            cache.lookup(id2, &src, "q2", "", 0, 1, now + Duration::from_secs(3)),
            SnapshotLookup::Miss
        ));
        assert!(matches!(
            cache.lookup(id1, &src, "q1", "", 0, 1, now + Duration::from_secs(3)),
            SnapshotLookup::Hit { .. }
        ));
        assert!(matches!(
            cache.lookup(id3, &src, "q3", "", 0, 1, now + Duration::from_secs(3)),
            SnapshotLookup::Hit { .. }
        ));
    }

    #[test]
    fn grow_appends_only_unseen_ids_preserving_prefix_and_updating_total_bytes() {
        let mut cache = HybridSearchSnapshotCache::default();
        let src = source("repo1");
        let t0 = Instant::now();
        let id = insert_cached(
            &mut cache,
            src.clone(),
            "auth",
            "",
            vec![(10, 0.95), (20, 0.85)],
            2,
            false,
            false,
            t0,
        );
        let bytes_before = cache.total_bytes();

        // Re-query returns reordered/shifted scores for existing IDs 20 and 10
        // plus new unseen IDs 30, 40, 50 (and a duplicate 30).
        let fresh = vec![
            (20, 0.99),
            (10, 0.50),
            (30, 0.70),
            (40, 0.65),
            (30, 0.60),
            (50, 0.55),
        ];
        assert!(cache.grow(
            id,
            &src,
            "auth",
            "",
            fresh,
            6,
            true,
            false,
            t0 + Duration::from_secs(10),
        ));
        assert!(cache.total_bytes() >= bytes_before);

        match cache.lookup(id, &src, "auth", "", 0, 10, t0 + Duration::from_secs(11)) {
            SnapshotLookup::Hit {
                slice,
                ranked_len,
                fetched_window,
                exhausted,
                truncated,
            } => {
                // Earlier prefix keeps exact original order & scores; unseen IDs appended once.
                assert_eq!(
                    slice,
                    vec![(10, 0.95), (20, 0.85), (30, 0.70), (40, 0.65), (50, 0.55),]
                );
                assert_eq!(ranked_len, 5);
                assert_eq!(fetched_window, 6);
                assert!(exhausted);
                assert!(!truncated);
            }
            _ => panic!("expected Hit after grow"),
        }
    }

    #[test]
    fn parse_search_cursor_separates_prefixes_and_rejects_nonzero_c() {
        assert!(matches!(
            parse_search_cursor(None).unwrap(),
            SearchCursor::Path(None)
        ));
        assert!(matches!(
            parse_search_cursor(Some("p:src/a.rs")).unwrap(),
            SearchCursor::Path(Some("src/a.rs"))
        ));
        assert!(matches!(
            parse_search_cursor(Some("c:0")).unwrap(),
            SearchCursor::ContentStart
        ));
        assert!(matches!(
            parse_search_cursor(Some("f:12")).unwrap(),
            SearchCursor::Fts(12)
        ));
        assert!(matches!(
            parse_search_cursor(Some("h:7:4")).unwrap(),
            SearchCursor::HybridSnapshot {
                snapshot_id: 7,
                offset: 4
            }
        ));
        assert!(matches!(
            parse_search_cursor(Some("hf:7:4")).unwrap(),
            SearchCursor::HybridFtsContinuation {
                snapshot_id: 7,
                fts_offset: 4
            }
        ));
        assert!(matches!(
            parse_search_cursor(Some("c:1")),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            parse_search_cursor(Some("c:abc")),
            Err(AppError::InvalidInput(_))
        ));
        assert!(matches!(
            parse_search_cursor(Some("bogus")),
            Err(AppError::InvalidInput(_))
        ));
    }
}
