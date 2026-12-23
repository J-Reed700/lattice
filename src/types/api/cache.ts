/**
 * Cache API Types
 *
 * Type definitions for LLM cache statistics.
 */

export interface LLMCacheStats {
  hits: number;
  misses: number;
  totalTokensSaved: number;
  hitRatePercent: number;
}
