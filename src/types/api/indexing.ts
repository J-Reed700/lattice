/**
 * Indexing status API types.
 *
 * `IndexingSnapshot` is the shape of both the `get_index_progress` command
 * (after `normalizeIndexProgress`) and the `indexing://progress` Tauri event,
 * so one type serves the poll and the push.
 */
import type { IndexStatus } from '../index';

/** One file that failed during the current indexing run. */
export type IndexingFailure = import('../../lib/bindings').IndexingFailure;

export interface IndexingSnapshot {
  totalFiles: number;
  processed: number;
  failed: number;
  currentFile?: string | null;
  status: IndexStatus;
  percentage: number;
  estimatedRemainingMs?: number | null;
  /** True while a run is paused. Drives Pause vs Resume. */
  paused: boolean;
  /** Newest first, capped at 50, cleared when a new run starts. */
  failures: IndexingFailure[];
}
