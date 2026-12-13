/**
 * Centralized Tauri Event Type System
 *
 * This file provides a type-safe, namespaced system for all Tauri IPC events.
 * All event listeners MUST use types from this file to ensure consistency.
 *
 * Architecture: Operation Bedrock
 * - Namespaced domains (Downloads, Models, Vault)
 * - Type-safe event names via TauriEventNames constant
 * - Runtime validation via Zod schemas
 * - Use `listen<TauriEvents.Namespace.EventType>()` from '@tauri-apps/api/event' for listening
 */

import { listen, type UnlistenFn } from '@tauri-apps/api/event';

import {
  EventValidationError,
  v,
  type EventValidator,
  type InferEvent,
} from './eventValidator';

export { EventValidationError };


/**
 * Runtime validation schemas for Tauri IPC event payloads.
 * Use these to validate events at the IPC boundary to catch
 * backend/frontend schema mismatches.
 */
export namespace EventSchemas {
  export namespace Downloads {
    export const FileSnapshot = v.object({
      id: v.string(),
      filename: v.string(),
      bytesDownloaded: v.number(),
      totalBytes: v.number(),
      status: v.enum(['pending', 'downloading', 'paused', 'completed', 'error', 'cancelled']),
      errorMessage: v.optional(v.nullable(v.string())),
    });

    export const Single = v.object({
      kind: v.literal('single'),
      id: v.string(),
      filename: v.string(),
      bytesDownloaded: v.number(),
      totalBytes: v.nullable(v.number()),
      bytesPerSecond: v.number(),
      percentage: v.nullable(v.number()),
      etaSeconds: v.nullable(v.number()),
      status: v.enum(['pending', 'downloading', 'paused', 'completed', 'error', 'cancelled']),
      // Absent from older payloads.
      destination: v.optional(v.string()),
      modelId: v.optional(v.nullable(v.string())),
      modelName: v.optional(v.nullable(v.string())),
      errorMessage: v.optional(v.nullable(v.string())),
    });

    export const Batch = v.object({
      kind: v.literal('batch'),
      id: v.string(),
      groupName: v.string(),
      files: v.array(FileSnapshot),
      totalFiles: v.number(),
      completedFiles: v.number(),
      aggregateBytesDownloaded: v.number(),
      aggregateTotalBytes: v.number(),
      aggregateBytesPerSecond: v.number(),
      aggregatePercentage: v.number(),
      aggregateEtaSeconds: v.nullable(v.number()),
      status: v.enum(['pending', 'downloading', 'paused', 'completed', 'error', 'cancelled']),
    });

    export const StateSnapshot = v.discriminatedUnion('kind', [Single, Batch]);

    export const Completed = v.object({
      modelId: v.string(),
      modelName: v.string(),
      totalSize: v.number(),
      fileCount: v.number(),
      timestamp: v.string(),
    });

    export const Failed = v.object({
      id: v.string(),
      error: v.string(),
    });

    export type FileSnapshot = InferEvent<typeof FileSnapshot>;
    export type Single = InferEvent<typeof Single>;
    export type Batch = InferEvent<typeof Batch>;
    export type StateSnapshot = InferEvent<typeof StateSnapshot>;
    export type Completed = InferEvent<typeof Completed>;
    export type Failed = InferEvent<typeof Failed>;
  }

  export namespace Models {
    /// Phases: `started → ready | skipped | failed`.
    export const WarmupStatus = v.object({
      role: v.enum(['chat', 'utility', 'embedding', 'learning']),
      phase: v.enum(['started', 'ready', 'skipped', 'failed']),
      error: v.optional(v.nullable(v.string())),
      degraded: v.optional(v.nullable(v.string())),
      revision: v.number(),
    });
    export type WarmupStatus = InferEvent<typeof WarmupStatus>;
  }

  export namespace Vault {
    /// SQL save succeeded but markdown mirror failed.
    export const WriteError = v.object({
      noteId: v.optional(v.nullable(v.string())),
      target: v.string(),
      error: v.string(),
    });

    /// External `.md` edit imported into SQLite by the watcher.
    export const NoteImported = v.object({
      noteId: v.string(),
    });

    /// A note changed in Lattice and outside it at once; both versions were kept.
    export const NoteConflict = v.discriminatedUnion('kind', [
      v.object({
        kind: v.literal('keptCopy'),
        id: v.string(),
        noteId: v.string(),
        noteTitle: v.string(),
        copyId: v.string(),
        copyTitle: v.string(),
      }),
      v.object({
        kind: v.literal('setAside'),
        id: v.string(),
        noteId: v.string(),
        noteTitle: v.string(),
        setAsidePath: v.string(),
      }),
    ]);
    export type NoteConflict = InferEvent<typeof NoteConflict>;
  }

  export namespace WebPageSnapshot {
    /// One frozen copy of a cited page, as `WebPageSnapshotDto` in the bindings.
    export const Snapshot = v.object({
      id: v.string(),
      conversationId: v.string(),
      requestedUrl: v.string(),
      finalUrl: v.nullable(v.string()),
      normalizedUrl: v.string(),
      title: v.nullable(v.string()),
      status: v.enum(['pending', 'ready', 'failed']),
      method: v.nullable(v.string()),
      capturedAt: v.nullable(v.string()),
      byteSize: v.nullable(v.number()),
      sha256: v.nullable(v.string()),
      resourceCount: v.number(),
      missingResourceCount: v.number(),
      partial: v.boolean(),
      partialReasons: v.array(v.string()),
      errorCode: v.nullable(v.string()),
      errorMessage: v.nullable(v.string()),
      faviconDataUrl: v.nullable(v.string()),
      progressMessage: v.nullable(v.string()),
      verified: v.nullable(v.boolean()),
      readerText: v.optional(v.nullable(v.string())),
    });

    /// Every status flip and progress step of a capture, debounced by the backend.
    export const Changed = v.object({
      conversationId: v.string(),
      url: v.string(),
      snapshot: Snapshot,
    });

    /// A link clicked inside a frozen page. The page itself never navigates.
    export const Link = v.object({
      snapshotId: v.string(),
      url: v.string(),
    });
  }
}


export namespace TauriEvents {
  export namespace Downloads {
    /**
     * Download status for both single and batch downloads
     */
    export type DownloadStatus = 'pending' | 'downloading' | 'paused' | 'completed' | 'error' | 'cancelled';

    /**
     * Per-file status for multi-file downloads
     */
    export type FileStatus = 'pending' | 'downloading' | 'paused' | 'completed' | 'error' | 'cancelled';

    /**
     * Per-file progress information for batch downloads
     */
    export interface FileSnapshot {
      id: string;
      filename: string;
      bytesDownloaded: number;
      totalBytes: number;
      status: FileStatus;
      errorMessage?: string | null;
    }

    /**
     * Single file download snapshot
     *
     * Represents simple downloads with one file (PDFs, images, documents).
     * Architecturally distinct from Batch which handles multi-file model downloads.
     */
    export interface Single {
      kind: 'single';
      id: string;
      filename: string;
      bytesDownloaded: number;
      totalBytes: number | null;
      bytesPerSecond: number;
      percentage: number | null;
      etaSeconds: number | null;
      status: DownloadStatus;
      /** The full final path; absent from older payloads. */
      destination?: string;
      modelId?: string | null;
      modelName?: string | null;
      errorMessage?: string | null;
    }

    /**
     * Multi-file download batch snapshot
     *
     * Represents complex downloads with multiple files (LLM models with tokenizer, config, weights).
     * Provides aggregate metrics across all files in the batch.
     */
    export interface Batch {
      kind: 'batch';
      id: string;
      groupName: string;
      files: FileSnapshot[];
      totalFiles: number;
      completedFiles: number;
      aggregateBytesDownloaded: number;
      aggregateTotalBytes: number;
      aggregateBytesPerSecond: number;
      aggregatePercentage: number;
      aggregateEtaSeconds: number | null;
      status: DownloadStatus;
    }

    /**
     * Discriminated union of download snapshots
     */
    export type StateSnapshot = Single | Batch;

    /**
     * Download completed event
     * Emitted when a download is fully written and ready.
     * Note: uses camelCase to match Rust serialization.
     */
    export interface Completed {
      modelId: string;
      modelName: string;
      totalSize: number;
      fileCount: number;
      timestamp: string;
    }

    /**
     * Download failed event
     * Emitted when a download fails
     */
    export interface Failed {
      id: string;
      error: string;
    }
  }

  export namespace WebPageSnapshot {
    export type Snapshot = InferEvent<typeof EventSchemas.WebPageSnapshot.Snapshot>;
    export type Changed = InferEvent<typeof EventSchemas.WebPageSnapshot.Changed>;
    export type Link = InferEvent<typeof EventSchemas.WebPageSnapshot.Link>;
  }
}


/**
 * Type-safe event name constants
 * Use these instead of string literals for event names
 */
export const TauriEventNames = {
  Downloads: {
    // Progress snapshots for every download, discriminated by payload.kind and payload.status
    Event: 'download:progress' as const,
    // Terminal events, emitted alongside the final progress snapshot
    Completed: 'download:completed' as const,
    Failed: 'download:failed' as const,
  },
  Indexing: {
    // Single event name for all indexing events (discriminated by payload.type)
    Event: 'indexing-progress' as const,
  },
  Models: {
    /// Warm-up status of a model role, from the boot pre-warm and from Settings.
    /// Backend fires `started → ready|skipped|failed` per role, each numbered
    /// by `revision`.
    WarmupStatus: 'model:warmup-status' as const,
  },
  LLM: {
    StreamChunk: 'llm-stream' as const,
    QueryStarted: 'llm-query-started' as const,
    QueryCompleted: 'llm-query-completed' as const,
  },
  FileWatch: {
    Event: 'file-watch-event' as const,
    Started: 'file-watch-started' as const,
    Error: 'file-watch-error' as const,
  },
  Search: {
    Started: 'search-started' as const,
    Complete: 'search-complete' as const,
  },
  Vault: {
    WriteError: 'vault:write-error' as const,
    NoteImported: 'vault:note-imported' as const,
    NoteConflict: 'vault:note-conflict' as const,
  },
  WebPageSnapshot: {
    Changed: 'web-page-snapshot:changed' as const,
    Link: 'web-page-snapshot:link' as const,
  },
} as const;


/**
 * `status` values on `llm-stream` events that carry something other than text.
 * `Captured` and `Verification` arrive after the turn has returned, in that
 * order: the cited pages the answer never read are captured, then its
 * grounding check runs, both in the background and reporting on the turn's own
 * request id.
 */
export const ChatStreamStatus = {
  Step: 'step' as const,
  Retrieval: 'retrieval' as const,
  Captured: 'captured' as const,
  Verification: 'verification' as const,
} as const;


/**
 * Listen to a Tauri event with runtime validation of the payload
 *
 * This catches backend/frontend schema mismatches at runtime by validating
 * the event payload against a Zod schema before calling the handler.
 *
 * @example
 * ```typescript
 * const unlisten = await listenValidated(
 *   TauriEventNames.Downloads.Event,
 *   EventSchemas.Downloads.StateSnapshot,
 *   (event) => {
 *     // event.payload is guaranteed to match the schema
 *     console.log('Progress:', event.payload.bytes_downloaded);
 *   },
 *   (error) => {
 *     // Handle validation errors
 *     console.error('Invalid event payload:', error);
 *   }
 * );
 * ```
 */
export function formatValidationError(error: EventValidationError): string {
  return error.format();
}

export async function listenValidated<T>(
  eventName: string,
  schema: EventValidator<T>,
  handler: (event: { payload: T }) => void,
  onValidationError?: (error: EventValidationError) => void
): Promise<UnlistenFn> {
  return listen<unknown>(eventName, (event) => {
    const result = schema.safeParse(event.payload);

    if (result.success) {
      handler({ payload: result.data });
    } else {
      if (onValidationError) {
        onValidationError(result.error);
      } else {
        console.error(
          `[IPC Event Validation Error] Event '${eventName}' failed validation:`,
          formatValidationError(result.error)
        );
      }
    }
  });
}
