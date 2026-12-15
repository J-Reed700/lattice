//! `CorpusSearchPort` implementation for [`ExplorerCorpusAdapter`].
//!
//! Executes two-phase search scoped to a single Explorer folder:
//! - Phase 1 (`p:`): keyset-paginated filename/path hits (zero FTS/hybrid work
//!   while filename pages fill).
//! - Phase 2 (`c:0`, `f:<offset>`, `h:<snapshot_id>:<offset>`): content passage
//!   hits via either progressive cached hybrid search (open folder) or
//!   deterministic read-only FTS5 pagination (closed folder or `f:` cursor).

use super::super::index::search::{join_relative, FolderHit, FolderSearch};
use super::search_support::{
    map_path_cursor_in, map_path_cursor_out, parse_search_cursor, path_hit, stable_bm25_score,
    InsertOutcome, SearchCursor, SnapshotLookup, INITIAL_HYBRID_WINDOW_PAGES,
    SESSION_EXPIRED_MESSAGE,
};
use super::{
    basename, normalize_relative_path, strip_offset, ExplorerCorpusAdapter,
    DEFAULT_SEARCH_PAGE_SIZE, MAX_PAGE_SIZE, PROVIDER_ID,
};
use crate::infrastructure::passage_index::chunking::lines as chunker;
use crate::infrastructure::passage_index::registry;
use async_trait::async_trait;
use lattice_core::application::contracts::corpus::{
    CorpusSearchHitDto, CorpusSearchPageDto, CorpusSearchRequestDto,
};
use lattice_core::application::ports::corpus::CorpusSearchPort;
use lattice_core::domain::corpus::{CorpusIndexState, CorpusSearchMatchKind, CorpusSourceId};
use lattice_core::shared::fs::language::language_for;
use lattice_core::shared::{AppError, Result};
use std::path::{Path, PathBuf};
use std::time::Instant;

enum ContentContinuation {
    Start,
    Fts(u32),
    Hybrid { snapshot_id: u64, offset: usize },
}

fn hybrid_hit(source_id: &CorpusSourceId, hit: FolderHit) -> CorpusSearchHitDto {
    let name = basename(&hit.path);
    let language = language_for(&hit.path);
    CorpusSearchHitDto {
        source_id: source_id.clone(),
        path: hit.path,
        name,
        language,
        start_line: Some(hit.start_line),
        end_line: Some(hit.end_line),
        snippet: hit.text,
        score: hit.score,
        match_kind: CorpusSearchMatchKind::Hybrid,
    }
}

impl ExplorerCorpusAdapter {
    async fn fetch_ranked_window(
        &self,
        folder_search: &FolderSearch,
        query: &str,
        path_prefix: &str,
        window: usize,
    ) -> Result<(Vec<(i64, f32)>, bool, bool)> {
        let mut raw = folder_search
            .search_ranked_ids(
                query,
                (!path_prefix.is_empty()).then_some(path_prefix),
                window.saturating_add(1),
            )
            .await?;
        let (exhausted, truncated) = if raw.len() > window {
            raw.truncate(window);
            if window >= self.max_search_top_k {
                (true, true)
            } else {
                (false, false)
            }
        } else {
            (true, false)
        };
        Ok((raw, exhausted, truncated))
    }

    #[allow(clippy::too_many_arguments)]
    async fn collect_hybrid_page(
        &self,
        folder_search: &FolderSearch,
        source_id: &CorpusSourceId,
        query: &str,
        path_prefix: &str,
        snapshot_id: u64,
        start_offset: usize,
        needed: usize,
        mut hits: Vec<CorpusSearchHitDto>,
        index_state: CorpusIndexState,
    ) -> Result<CorpusSearchPageDto> {
        let mut cursor_offset = start_offset;
        let mut collected = 0usize;
        let mut final_ranked_len = 0usize;
        let mut final_exhausted = false;
        let mut final_truncated = false;

        while collected < needed {
            let remaining = needed.saturating_sub(collected);
            let lookup = {
                let mut cache = self.hybrid_snapshots.lock();
                cache.lookup(
                    snapshot_id,
                    source_id,
                    query,
                    path_prefix,
                    cursor_offset,
                    remaining,
                    Instant::now(),
                )
            };
            match lookup {
                SnapshotLookup::Mismatch => {
                    return Err(AppError::InvalidInput(format!(
                        "Invalid search cursor: h:{snapshot_id}:{cursor_offset}"
                    )));
                }
                SnapshotLookup::Miss => {
                    return Err(AppError::InvalidInput(SESSION_EXPIRED_MESSAGE.to_string()));
                }
                SnapshotLookup::Hit {
                    slice,
                    ranked_len,
                    fetched_window,
                    exhausted,
                    truncated,
                } => {
                    final_ranked_len = ranked_len;
                    final_exhausted = exhausted;
                    final_truncated = truncated;

                    if !slice.is_empty() {
                        cursor_offset = cursor_offset.saturating_add(slice.len());
                        let hydrated = folder_search.hydrate_ranked(&slice).await?;
                        for hit in hydrated {
                            hits.push(hybrid_hit(source_id, hit));
                            collected += 1;
                        }
                        continue;
                    }

                    if exhausted {
                        break;
                    }

                    let next_window = fetched_window
                        .saturating_mul(2)
                        .max(cursor_offset.saturating_add(remaining).saturating_add(1))
                        .min(self.max_search_top_k);
                    if next_window <= fetched_window {
                        final_exhausted = true;
                        break;
                    }
                    let (fresh_ranked, new_exhausted, new_truncated) = self
                        .fetch_ranked_window(folder_search, query, path_prefix, next_window)
                        .await?;
                    let grew = {
                        let mut cache = self.hybrid_snapshots.lock();
                        cache.grow(
                            snapshot_id,
                            source_id,
                            query,
                            path_prefix,
                            fresh_ranked,
                            next_window,
                            new_exhausted,
                            new_truncated,
                            Instant::now(),
                        )
                    };
                    if !grew {
                        return Err(AppError::InvalidInput(SESSION_EXPIRED_MESSAGE.to_string()));
                    }
                }
            }
        }

        let (next_cursor, truncated) = if cursor_offset < final_ranked_len || !final_exhausted {
            (Some(format!("h:{snapshot_id}:{cursor_offset}")), false)
        } else {
            (None, final_truncated)
        };
        Ok(CorpusSearchPageDto {
            source_id: source_id.clone(),
            hits,
            next_cursor,
            index_state,
            truncated,
        })
    }

    #[allow(clippy::too_many_arguments)]
    async fn search_fts_page(
        &self,
        index_dir: &Path,
        full_prefix: &str,
        index_offset: &str,
        source_id: &CorpusSourceId,
        query: &str,
        raw_offset: u32,
        needed: usize,
        mut hits: Vec<CorpusSearchHitDto>,
        index_state: CorpusIndexState,
    ) -> Result<CorpusSearchPageDto> {
        let fetch_size = u32::try_from(needed)
            .unwrap_or(MAX_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let Some(fts_page) =
            registry::search_passages_fts(index_dir, full_prefix, query, raw_offset, fetch_size)
                .await?
        else {
            return Ok(CorpusSearchPageDto {
                source_id: source_id.clone(),
                hits,
                next_cursor: None,
                index_state,
                truncated: false,
            });
        };

        let fetched_len = fts_page.hits.len();
        let has_more = fts_page.has_more;
        for hit in fts_page.hits {
            let Some(path) = strip_offset(index_offset, &hit.passage.document) else {
                continue;
            };
            let name = basename(&path);
            let language = language_for(&path);
            let start_line = u32::try_from(hit.passage.start).unwrap_or(u32::MAX);
            let end_line = u32::try_from(hit.passage.end).unwrap_or(u32::MAX);
            hits.push(CorpusSearchHitDto {
                source_id: source_id.clone(),
                path,
                name,
                language,
                start_line: Some(start_line),
                end_line: Some(end_line),
                snippet: chunker::body_of(&hit.passage.text).to_string(),
                score: stable_bm25_score(hit.bm25),
                match_kind: CorpusSearchMatchKind::Lexical,
            });
        }

        let next_cursor = if has_more && fetched_len > 0 {
            let next_offset =
                raw_offset.saturating_add(u32::try_from(fetched_len).unwrap_or(fetch_size));
            Some(format!("f:{next_offset}"))
        } else {
            None
        };
        Ok(CorpusSearchPageDto {
            source_id: source_id.clone(),
            hits,
            next_cursor,
            index_state,
            truncated: false,
        })
    }
}

#[async_trait]
impl CorpusSearchPort for ExplorerCorpusAdapter {
    fn provider_id(&self) -> &'static str {
        PROVIDER_ID
    }

    async fn search(&self, req: &CorpusSearchRequestDto) -> Result<CorpusSearchPageDto> {
        let row = self.resolve_folder(&req.source_id).await?;
        let root_path = PathBuf::from(&row.root);
        let index_state = self.folder_index_state(&root_path).await;
        let query = req.query.trim();
        if query.is_empty() {
            return Ok(CorpusSearchPageDto {
                source_id: req.source_id.clone(),
                hits: Vec::new(),
                next_cursor: None,
                index_state,
                truncated: false,
            });
        }

        let page_size = req
            .page_size
            .unwrap_or(DEFAULT_SEARCH_PAGE_SIZE)
            .clamp(1, MAX_PAGE_SIZE);
        let phase = parse_search_cursor(req.cursor.as_deref())?;
        let path_prefix = normalize_relative_path(req.path_prefix.as_deref().unwrap_or(""))?;
        let (_, index_dir, index_offset) = self.manager.resolve_index(&root_path).await;
        let full_prefix = join_relative(&index_offset, &path_prefix);

        // Phase 1: Filename matches first (keyset-paginated, zero FTS or
        // hybrid search while filename pages are being served). Content
        // passages are never excluded by filename matches in Phase 2.
        let mut hits: Vec<CorpusSearchHitDto> = Vec::new();
        let continuation = match phase {
            SearchCursor::Path(rel_cursor) => {
                let mapped_cursor = map_path_cursor_in(&index_offset, rel_cursor);
                if let Some(path_page) = registry::list_documents_page(
                    &index_dir,
                    &full_prefix,
                    Some(query),
                    None,
                    mapped_cursor.as_deref(),
                    page_size,
                )
                .await?
                {
                    hits.extend(
                        path_page
                            .items
                            .into_iter()
                            .filter_map(|item| strip_offset(&index_offset, &item.key))
                            .map(|path| path_hit(&req.source_id, path)),
                    );
                    if path_page.next_cursor.is_some() {
                        let next_cursor = map_path_cursor_out(&index_offset, path_page.next_cursor);
                        return Ok(CorpusSearchPageDto {
                            source_id: req.source_id.clone(),
                            hits,
                            next_cursor,
                            index_state,
                            truncated: false,
                        });
                    }
                    if hits.len() >= page_size as usize {
                        // Filename matches filled this page cleanly; defer
                        // Phase 2 (content search) until the next page.
                        return Ok(CorpusSearchPageDto {
                            source_id: req.source_id.clone(),
                            hits,
                            next_cursor: Some("c:0".to_string()),
                            index_state,
                            truncated: false,
                        });
                    }
                }
                ContentContinuation::Start
            }
            SearchCursor::ContentStart => ContentContinuation::Start,
            SearchCursor::Fts(offset) => ContentContinuation::Fts(offset),
            SearchCursor::HybridSnapshot {
                snapshot_id,
                offset,
            } => ContentContinuation::Hybrid {
                snapshot_id,
                offset,
            },
        };

        let needed = (page_size as usize).saturating_sub(hits.len());

        // Phase 2: Content passage matches.
        match continuation {
            ContentContinuation::Fts(raw_offset) => {
                // `f:<offset>` ALWAYS continues on closed-store read-only FTS5,
                // even if the folder opened in Explorer between pages.
                self.search_fts_page(
                    &index_dir,
                    &full_prefix,
                    &index_offset,
                    &req.source_id,
                    query,
                    raw_offset,
                    needed,
                    hits,
                    index_state,
                )
                .await
            }
            ContentContinuation::Hybrid {
                snapshot_id,
                offset,
            } => {
                // Validate cursor against the cache BEFORE checking folder state
                // so expired/evicted sessions ALWAYS fail consistently regardless
                // of whether the folder is open or closed.
                let validation = {
                    let mut cache = self.hybrid_snapshots.lock();
                    cache.validate(
                        snapshot_id,
                        &req.source_id,
                        query,
                        &path_prefix,
                        Instant::now(),
                    )
                };
                match validation {
                    SnapshotLookup::Mismatch => {
                        return Err(AppError::InvalidInput(format!(
                            "Invalid search cursor: h:{snapshot_id}:{offset}"
                        )));
                    }
                    SnapshotLookup::Miss => {
                        return Err(AppError::InvalidInput(SESSION_EXPIRED_MESSAGE.to_string()));
                    }
                    SnapshotLookup::Hit { .. } => {}
                }
                let Some(folder_search) = self.manager.search_for(&root_path).await else {
                    return Err(AppError::InvalidInput(SESSION_EXPIRED_MESSAGE.to_string()));
                };
                self.collect_hybrid_page(
                    &folder_search,
                    &req.source_id,
                    query,
                    &path_prefix,
                    snapshot_id,
                    offset,
                    needed,
                    hits,
                    index_state,
                )
                .await
            }
            ContentContinuation::Start => {
                if let Some(folder_search) = self.manager.search_for(&root_path).await {
                    let initial_window = (page_size as usize)
                        .saturating_mul(INITIAL_HYBRID_WINDOW_PAGES)
                        .max(needed.saturating_add(1))
                        .min(self.max_search_top_k);
                    let (ranked, exhausted, truncated) = self
                        .fetch_ranked_window(&folder_search, query, &path_prefix, initial_window)
                        .await?;
                    let outcome = self.hybrid_snapshots.lock().insert(
                        req.source_id.clone(),
                        query.to_string(),
                        path_prefix.clone(),
                        ranked,
                        initial_window,
                        exhausted,
                        truncated,
                        Instant::now(),
                    );
                    match outcome {
                        InsertOutcome::Cached(snapshot_id) => {
                            return self
                                .collect_hybrid_page(
                                    &folder_search,
                                    &req.source_id,
                                    query,
                                    &path_prefix,
                                    snapshot_id,
                                    0,
                                    needed,
                                    hits,
                                    index_state,
                                )
                                .await;
                        }
                        InsertOutcome::Oversized(ranked) => {
                            let mut consumed = 0usize;
                            let mut collected = 0usize;
                            while collected < needed && consumed < ranked.len() {
                                let remaining = needed.saturating_sub(collected);
                                let end = consumed.saturating_add(remaining).min(ranked.len());
                                let Some(slice) = ranked.get(consumed..end) else {
                                    break;
                                };
                                if slice.is_empty() {
                                    break;
                                }
                                consumed = end;
                                let hydrated = folder_search.hydrate_ranked(slice).await?;
                                for hit in hydrated {
                                    hits.push(hybrid_hit(&req.source_id, hit));
                                    collected += 1;
                                }
                            }
                            let page_truncated = truncated || consumed < ranked.len() || !exhausted;
                            return Ok(CorpusSearchPageDto {
                                source_id: req.source_id.clone(),
                                hits,
                                next_cursor: None,
                                index_state,
                                truncated: page_truncated,
                            });
                        }
                    }
                }

                self.search_fts_page(
                    &index_dir,
                    &full_prefix,
                    &index_offset,
                    &req.source_id,
                    query,
                    0,
                    needed,
                    hits,
                    index_state,
                )
                .await
            }
        }
    }
}
