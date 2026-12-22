import { useCallback, useEffect } from 'react';

import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';
import { z } from 'zod';

import { useApi } from '@/contexts/ApiContext';
import VaultAPI, { type ApiClient } from '@/lib/api';
import { describeFailure } from '@/lib/errorHandling';
import { ErrorCode } from '@/types/api/errorCodes';
import type { ApiFailure } from '@/types/api/result';
import type { DownloadStatus, DownloadState } from '@/types/downloads';
import { TauriEventNames, EventSchemas, TauriEvents, listenValidated } from '@/types/events';

import { useDownloadStore } from '../stores/downloadStore';


export const DOWNLOADS_QUERY_KEY = ['downloads'] as const;

const STATUS_TO_STATE: Record<string, DownloadState> = {
  pending: 'Pending',
  downloading: 'Downloading',
  paused: 'Paused',
  completed: 'Completed',
  error: 'Failed',
  cancelled: 'Cancelled',
  failed: 'Failed',
};

export const toDownloadState = (status: string): DownloadState =>
  STATUS_TO_STATE[status.toLowerCase()] ?? 'Pending';

/**
 * A file's path inside its model folder (`1_Pooling/config.json`), which is
 * what the backend's batch snapshot calls it. The bare file name is not enough:
 * a sentence-transformers model has two `config.json` files, and keyed by that
 * one row silently replaced the other.
 */
export const fileNameWithinModel = (
  download: Pick<DownloadStatus, 'destination' | 'model_id'>
): string => {
  const path = download.destination.replace(/\\/g, '/');
  if (download.model_id) {
    const marker = `/${download.model_id}/`;
    const at = path.lastIndexOf(marker);
    if (at >= 0) return path.slice(at + marker.length);
  }
  return path.split('/').pop() ?? 'unknown';
};

const cacheKeyFor = (download: DownloadStatus): string =>
  download.model_id ? `${download.model_id}:${fileNameWithinModel(download)}` : download.id;

const findByBackendId = (
  downloads: Map<string, DownloadStatus>,
  backendId: string
): [string, DownloadStatus] | undefined => {
  for (const entry of downloads) {
    if (entry[1].id === backendId) return entry;
  }
  return undefined;
};

export async function fetchDownloadMap(api: ApiClient = VaultAPI): Promise<Map<string, DownloadStatus>> {
  const result = await api.listDownloads();
  if (!result.ok) throw new Error(describeFailure(result));
  return new Map(result.data.map((download) => [
    cacheKeyFor(download),
    { ...download, state: toDownloadState(download.state) },
  ]));
}

function mergeDownloadMap(
  current: Map<string, DownloadStatus>,
  fetched: Map<string, DownloadStatus>
): Map<string, DownloadStatus> {
  if (current.size === 0) return fetched;
  const next = new Map(fetched);

  for (const [key, existing] of current) {
    const matchedEntry = next.has(key)
      ? ([key, next.get(key)!] as [string, DownloadStatus])
      : findByBackendId(next, existing.id);

    if (!matchedEntry) {
      next.set(key, existing);
      continue;
    }

    const [matchedKey, fetchedRow] = matchedEntry;
    const fetchedStatus = fetchedRow.state === 'Failed' ? 'error' : fetchedRow.state.toLowerCase();
    const shouldKeepExisting =
      isLateProgress(existing, fetchedStatus) ||
      (existing.state === 'Downloading' &&
        fetchedRow.state === 'Downloading' &&
        existing.bytes_downloaded > fetchedRow.bytes_downloaded);

    if (shouldKeepExisting) {
      if (matchedKey !== key) next.delete(matchedKey);
      next.set(key, existing);
    }
  }

  return next;
}

function updateDownloadCache(
  queryClient: QueryClient,
  updater: (current: Map<string, DownloadStatus>) => Map<string, DownloadStatus>
) {
  queryClient.setQueryData<Map<string, DownloadStatus>>(
    DOWNLOADS_QUERY_KEY,
    (current) => updater(current ?? new Map())
  );
}

const TERMINAL_STATES: ReadonlySet<DownloadStatus['state']> = new Set(['Completed', 'Failed', 'Cancelled']);
const TERMINAL_SNAPSHOT_STATUSES: ReadonlySet<string> = new Set(['completed', 'error', 'cancelled']);

/**
 * A progress snapshot that lands after the row already finished. Events are
 * not ordered against each other, so a late `downloading` tick would turn a
 * Completed row back into a running one. A retry or resume is not affected:
 * those actions re-read the list from the backend, which is authoritative.
 */
function isLateProgress(existing: DownloadStatus | undefined, status: string): boolean {
  return Boolean(existing && TERMINAL_STATES.has(existing.state) && !TERMINAL_SNAPSHOT_STATUSES.has(status));
}

/**
 * Each running file's part of a batch's speed, by session id. The event gives
 * only what the model transfers in all; the list, re-read every few seconds,
 * gives each file's own. So the total is shared in the proportion last known,
 * and evenly before any is, which keeps the files adding up to the model. A
 * file that has only just started has no speed yet, which is not a speed of 0:
 * it counts as the others' average until the list has measured it.
 */
function speedsWithinBatch(
  snapshot: TauriEvents.Downloads.Batch,
  current: Map<string, DownloadStatus>
): Map<string, number> {
  const running = snapshot.files.filter((file) => file.status === 'downloading');
  const lastKnown = running.map((file) => {
    const row = current.get(`${snapshot.id}:${file.filename}`) ?? findByBackendId(current, file.id)?.[1];
    if (row?.state !== 'Downloading') return null;
    if (row.bytes_per_second > 0) return row.bytes_per_second;
    return file.bytesDownloaded > row.bytes_downloaded ? null : 0;
  });
  const known = lastKnown.filter((speed): speed is number => speed !== null);
  const average = known.length > 0 ? known.reduce((sum, speed) => sum + speed, 0) / known.length : 0;
  const parts = lastKnown.map((speed) => speed ?? average);
  const total = parts.reduce((sum, part) => sum + part, 0);
  return new Map(running.map((file, index) => [
    file.id,
    snapshot.aggregateBytesPerSecond * (total > 0 ? parts[index] / total : 1 / running.length),
  ]));
}

/**
 * Reconcile an event snapshot into the query cache.
 *
 * A model begins life as a single session because its other file sessions have
 * not been created yet. Once the remaining sessions exist, the backend emits a
 * batch snapshot. Re-keying by the real session id removes that early standalone
 * row instead of leaving a permanently queued duplicate behind.
 */
export function applyDownloadSnapshot(
  current: Map<string, DownloadStatus>,
  snapshot: TauriEvents.Downloads.StateSnapshot
): Map<string, DownloadStatus> {
  const next = new Map(current);

  if (snapshot.kind === 'single') {
    const existingEntry = findByBackendId(current, snapshot.id);
    if (isLateProgress(existingEntry?.[1], snapshot.status)) return current;
    const storeKey = existingEntry?.[0] ?? snapshot.id;
    next.set(storeKey, toDownloadStatus(snapshot.id, snapshot, {
      modelId: snapshot.modelId ?? existingEntry?.[1]?.model_id ?? undefined,
      existing: existingEntry?.[1],
    }));
    return next;
  }

  const speeds = speedsWithinBatch(snapshot, current);
  for (const file of snapshot.files) {
    const storeKey = `${snapshot.id}:${file.filename}`;
    const existingEntry = findByBackendId(next, file.id);
    const existing = next.get(storeKey) ?? existingEntry?.[1];

    if (isLateProgress(existing, file.status)) continue;

    if (existingEntry && existingEntry[0] !== storeKey) {
      next.delete(existingEntry[0]);
    }

    const bytesPerSecond = speeds.get(file.id) ?? 0;
    const fileSnapshot: TauriEvents.Downloads.Single = {
      kind: 'single',
      id: file.id,
      filename: file.filename,
      bytesDownloaded: file.bytesDownloaded,
      // A batch says 0 for a size the server did not give; everywhere else that is null.
      totalBytes: file.totalBytes > 0 ? file.totalBytes : null,
      bytesPerSecond,
      percentage: file.totalBytes > 0
        ? (file.bytesDownloaded / file.totalBytes) * 100
        : null,
      etaSeconds: bytesPerSecond > 0 && file.totalBytes > file.bytesDownloaded
        ? (file.totalBytes - file.bytesDownloaded) / bytesPerSecond
        : null,
      status: file.status,
      errorMessage:
        file.status === 'error'
          ? file.errorMessage !== undefined
            ? file.errorMessage
            : (existing?.error_message ?? null)
          : null,
    };
    next.set(storeKey, toDownloadStatus(file.id, fileSnapshot, {
      modelId: snapshot.id,
      modelName: snapshot.groupName,
      existing,
    }));
  }

  return next;
}

interface SnapshotIdentity {
  modelId?: string;
  modelName?: string;
  existing?: DownloadStatus;
}

const toDownloadStatus = (
  id: string,
  snapshot: TauriEvents.Downloads.Single,
  identity: SnapshotIdentity = {}
): DownloadStatus => {
  const now = new Date().toISOString();
  const modelId = identity.modelId ?? snapshot.modelId ?? identity.existing?.model_id;
  const modelName = identity.modelName
    ?? identity.existing?.model_name
    ?? snapshot.modelName
    ?? modelId
    ?? snapshot.filename;
  const isTerminal = ['completed', 'error', 'cancelled'].includes(snapshot.status);
  return {
    id,
    url: identity.existing?.url || snapshot.filename,
    destination: snapshot.destination || identity.existing?.destination || snapshot.filename,
    state: toDownloadState(snapshot.status),
    bytes_downloaded: snapshot.bytesDownloaded,
    total_bytes: snapshot.totalBytes,
    bytes_per_second: snapshot.bytesPerSecond,
    percentage: snapshot.percentage,
    eta_seconds: snapshot.etaSeconds,
    error_message:
      snapshot.status === 'error'
        ? snapshot.errorMessage !== undefined
          ? snapshot.errorMessage
          : (identity.existing?.error_message ?? null)
        : null,
    retry_count: identity.existing?.retry_count ?? 0,
    created_at: identity.existing?.created_at ?? now,
    started_at: identity.existing?.started_at ?? null,
    completed_at: isTerminal ? (identity.existing?.completed_at ?? now) : null,
    model_id: modelId ?? null,
    model_name: modelName,
  };
};

export function useDownloadsListener(): void {
  const api = useApi();
  const queryClient = useQueryClient();
  const setListenerError = useDownloadStore((state) => state.setListenerError);

  useEffect(() => {
    let mounted = true;
    let unlistenProgress: (() => void) | null = null;
    let unlistenFailed: (() => void) | null = null;

    // Listen first, then read the list: a failed list must not leave the
    // session with no progress listener, and events that fire while the list
    // loads must not fall between the two.
    void (async () => {
      let progressListener: (() => void) | null = null;
      let failedListener: (() => void) | null = null;
      try {
        progressListener = await listenValidated(
          TauriEventNames.Downloads.Event,
          EventSchemas.Downloads.StateSnapshot,
          (event: { payload: EventSchemas.Downloads.StateSnapshot }) => {
            if (!mounted) return;
            updateDownloadCache(
              queryClient,
              (current) => applyDownloadSnapshot(current, event.payload)
            );
          },
          (error: z.ZodError) => {
            if (!mounted) return;
            console.error('[useDownloadsListener] Validation error:', error.format());
            setListenerError('Invalid download event received from backend');
          }
        );
        failedListener = await listenValidated(
          TauriEventNames.Downloads.Failed,
          EventSchemas.Downloads.Failed,
          (event: { payload: EventSchemas.Downloads.Failed }) => {
            if (!mounted) return;
            const { id, error } = event.payload;
            setListenerError(`Download failed: ${error}`);
            updateDownloadCache(queryClient, (current) => {
              const existingEntry = findByBackendId(current, id);
              if (!existingEntry) return current;
              const [storeKey, existing] = existingEntry;
              const next = new Map(current);
              next.set(storeKey, {
                ...existing,
                state: 'Failed',
                error_message: error,
                completed_at: existing.completed_at ?? new Date().toISOString(),
              });
              return next;
            });
          },
          (error: z.ZodError) =>
            console.error('[useDownloadsListener] Failed event validation error:', error.format())
        );
        if (mounted) {
          unlistenProgress = progressListener;
          unlistenFailed = failedListener;
        } else {
          progressListener();
          failedListener();
          return;
        }
      } catch (error) {
        progressListener?.();
        failedListener?.();
        if (!mounted) return;
        console.error('[useDownloadsListener] Setup error:', error);
        setListenerError(error instanceof Error ? error.message : 'Failed to setup download listener');
      }
      try {
        await queryClient.fetchQuery({
          queryKey: DOWNLOADS_QUERY_KEY,
          queryFn: async () => {
            const fetched = await fetchDownloadMap(api);
            const current = queryClient.getQueryData<Map<string, DownloadStatus>>(DOWNLOADS_QUERY_KEY);
            return current ? mergeDownloadMap(current, fetched) : fetched;
          },
        });
      } catch (error) {
        if (!mounted) return;
        console.error('[useDownloadsListener] Initial download list failed:', error);
        setListenerError(error instanceof Error ? error.message : 'Failed to load downloads');
      }
    })();

    return () => {
      mounted = false;
      unlistenProgress?.();
      unlistenFailed?.();
    };
  }, [api, queryClient, setListenerError]);
}

/** The session is already gone, so the row was stale rather than the action failing. */
const isStaleSessionError = (failure: ApiFailure): boolean =>
  failure.details?.code === ErrorCode.NOT_FOUND;

export function useDownloadActions() {
  const api = useApi();
  const queryClient = useQueryClient();
  const { data: downloads } = useQuery<Map<string, DownloadStatus>>({
    queryKey: DOWNLOADS_QUERY_KEY,
    queryFn: () => fetchDownloadMap(api),
    enabled: false,
    initialData: () => queryClient.getQueryData<Map<string, DownloadStatus>>(DOWNLOADS_QUERY_KEY),
  });
  const resolveBackendId = useCallback((storeKey: string): string => {
    const row = queryClient.getQueryData<Map<string, DownloadStatus>>(DOWNLOADS_QUERY_KEY)?.get(storeKey);
    return row?.id ?? storeKey;
  }, [queryClient]);
  const resyncFromBackend = useCallback(async () => {
    await queryClient.fetchQuery({ queryKey: DOWNLOADS_QUERY_KEY, queryFn: () => fetchDownloadMap(api), staleTime: 0 });
  }, [api, queryClient]);
  const runAction = useCallback(async (
    id: string,
    action: (backendId: string) => ReturnType<typeof VaultAPI.pauseDownload>,
    label: string
  ) => {
    const result = await action(resolveBackendId(id));
    if (!result.ok && !isStaleSessionError(result)) {
      throw new Error(`Failed to ${label} download: ${describeFailure(result)}`);
    }
    await resyncFromBackend();
  }, [resolveBackendId, resyncFromBackend]);

  const pauseDownload = useCallback((id: string) =>
    runAction(id, api.pauseDownload, 'pause'), [api.pauseDownload, runAction]);
  const resumeDownload = useCallback((id: string) =>
    runAction(id, api.resumeDownload, 'resume'), [api.resumeDownload, runAction]);
  const cancelDownload = useCallback((id: string) =>
    runAction(id, api.cancelDownload, 'cancel'), [api.cancelDownload, runAction]);
  const retryDownload = useCallback((id: string) =>
    runAction(id, api.retryDownload, 'retry'), [api.retryDownload, runAction]);
  const removeDownload = useCallback(async (id: string) => {
    const result = await api.removeDownload(resolveBackendId(id));
    if (!result.ok && !isStaleSessionError(result)) {
      throw new Error(`Failed to remove download: ${describeFailure(result)}`);
    }
    await resyncFromBackend();
  }, [api, resolveBackendId, resyncFromBackend]);
  const clearCompletedDownloads = useCallback(async (): Promise<number> => {
    const result = await api.clearCompletedDownloads();
    if (!result.ok) throw new Error(`Failed to clear completed downloads: ${describeFailure(result)}`);
    await resyncFromBackend();
    return result.data;
  }, [api, resyncFromBackend]);
  const fetchAllDownloads = useCallback(async (): Promise<void> => {
    await resyncFromBackend();
  }, [resyncFromBackend]);
  /**
   * A downloaded model's vision projector, by the model's own id. Resolves to
   * the download to follow, or `null` when the whole file is already there.
   */
  const startVisionProjectorDownload = useCallback(async (modelId: string): Promise<string | null> => {
    const result = await api.startVisionProjectorDownload(modelId);
    if (!result.ok) throw new Error(describeFailure(result));
    if (result.data.downloadId !== null) await resyncFromBackend();
    return result.data.downloadId;
  }, [api, resyncFromBackend]);

  return {
    pauseDownload,
    resumeDownload,
    cancelDownload,
    retryDownload,
    removeDownload,
    clearCompletedDownloads,
    fetchAllDownloads,
    startVisionProjectorDownload,
    downloads,
  };
}
