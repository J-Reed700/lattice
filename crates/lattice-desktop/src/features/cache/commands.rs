//! Tauri commands for clearing and inspecting the in-memory search query cache.

use crate::interfaces::di::Container;
use lattice_core::shared::error::AppError;
use serde::{Deserialize, Serialize};
use tauri::State;

#[derive(Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchCacheStats {
    pub size: usize,
    pub capacity: usize,
    pub hits: u64,
    pub misses: u64,
    pub total_time_saved_ms: u64,
    pub hit_rate: f64,
}

#[derive(Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct CacheMetrics {
    pub hits: u64,
    pub misses: u64,
    pub total_time_saved_ms: u64,
    pub hit_rate: f64,
}

/// Clears all entries from the in-memory search query cache.
#[tauri::command]
#[specta::specta]
pub fn clear_search_cache(container: State<'_, Container>) -> Result<(), AppError> {
    container.query_cache().clear();
    tracing::info!("Search cache manually cleared");
    Ok(())
}

/// Returns current size, capacity, hit/miss counts, and hit rate for the search cache.
#[tauri::command]
#[specta::specta]
pub fn get_cache_stats(container: State<'_, Container>) -> Result<SearchCacheStats, AppError> {
    let stats = container.query_cache().stats();
    Ok(SearchCacheStats {
        size: stats.size,
        capacity: stats.capacity,
        hits: stats.hits,
        misses: stats.misses,
        total_time_saved_ms: stats.total_time_saved_ms,
        hit_rate: stats.hit_rate,
    })
}

/// Returns cache performance metrics (subset of stats)
///
/// Provides focused performance metrics without size/capacity information. Lighter
/// weight than `get_cache_stats` for frequent polling or metric collection.
///
/// # Metrics Breakdown
///
/// - **hits**: Number of cache hits since startup
/// - **misses**: Number of cache misses since startup
/// - **total_time_saved_ms**: Estimated time saved by cache
/// - **hit_rate**: hits / (hits + misses), 0.0 to 1.0
///
/// # Difference from get_cache_stats
///
/// - **Lighter**: Excludes size/capacity information
/// - **Focused**: Performance metrics only
/// - **Use Case**: Frequent polling, metrics dashboards
///
/// # Architecture
///
/// Reads the metrics of the app's query cache, which the container holds
#[tauri::command]
#[specta::specta]
pub fn get_cache_metrics(container: State<'_, Container>) -> Result<CacheMetrics, AppError> {
    let metrics = container.query_cache().metrics();
    Ok(CacheMetrics {
        hits: metrics.hits,
        misses: metrics.misses,
        total_time_saved_ms: metrics.total_time_saved_ms,
        hit_rate: metrics.hit_rate,
    })
}

/// Convenience wrapper for clear_search_cache with shorter name
///
/// Provides backward compatibility for frontend code using the generic `clear_cache` name.
/// Delegates to `clear_search_cache` which clears the search query cache.
///
/// # Note
///
/// This is a convenience alias for `clear_search_cache`. Both commands perform
/// the same operation. Use whichever name is more convenient for your use case.
#[tauri::command]
#[specta::specta]
pub fn clear_cache(container: State<'_, Container>) -> Result<(), AppError> {
    clear_search_cache(container)
}
