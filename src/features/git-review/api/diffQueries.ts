import { useCallback, useEffect } from 'react';

import {
  keepPreviousData,
  queryOptions,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type { ApiClient } from '@/lib/api';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { invalidate } from './invalidation';
import { gitReviewKeys } from './keys';

/**
 * A snapshot's diff never changes, so it never goes stale. It carries both
 * whole texts, so an idle one is dropped after ten minutes rather than the
 * half hour other reads keep.
 */
const DIFF_GC_MS = 10 * 60_000;

/** How long diffs go quiet before the totals they taught the backend are read. */
const STATS_REFRESH_MS = 1000;

type Failure = ApiError;
const LOCAL_READ = { retry: false } as const;

/**
 * The snapshot's files through `filter`, in tree order, with what the filter
 * hid. Keyed on the filter, so editing a chip reads the list again; the old
 * list stays on screen until the new one lands. Idle until the review's
 * snapshot is known.
 */
export function useReviewFiles(reviewId: string, snapshotId: string | null, filter: Wire.FilterDto) {
  const api = useApi();
  return useQuery<Wire.FileChangeListDto, Failure>({
    queryKey: gitReviewKeys.files(reviewId, snapshotId ?? '', filter),
    queryFn: async () => unwrapApiResult(await api.gitReviewFiles(reviewId, snapshotId ?? '', filter)),
    enabled: snapshotId !== null,
    placeholderData: keepPreviousData,
    ...LOCAL_READ,
  });
}

export interface FileDiffArgs {
  reviewId: string;
  snapshotId: string;
  path: string;
  options: Wire.DiffOptionsDto;
  /** Reads past the usual size limit, once ("Load anyway"). */
  extended?: boolean;
}

export const fileDiffQueryOptions = (
  { reviewId, snapshotId, path, options, extended = false }: FileDiffArgs,
  api: ApiClient,
) =>
  queryOptions<Wire.FileDiffDto, Failure>({
    queryKey: gitReviewKeys.diff(reviewId, snapshotId, path, options, extended),
    queryFn: async () => unwrapApiResult(await api.gitReviewFileDiff(reviewId, snapshotId, path, options, extended)),
    staleTime: Infinity,
    gcTime: DIFF_GC_MS,
    ...LOCAL_READ,
  });

/** One file's diff. A snapshot's never changes, so it is read once. */
export function useFileDiff({ enabled = true, ...args }: FileDiffArgs & { enabled?: boolean }) {
  const api = useApi();
  return useQuery({ ...fileDiffQueryOptions(args, api), enabled });
}

/** Fetches a diff into the cache ahead of the column that will show it. */
export function prefetchFileDiff(
  queryClient: QueryClient,
  args: Omit<FileDiffArgs, 'extended'>,
  api: ApiClient,
): Promise<void> {
  return queryClient.prefetchQuery(fileDiffQueryOptions(args, api));
}

/** `prefetchFileDiff` through the page's own API and cache, so a view needs neither the singleton nor the client. */
export function usePrefetchFileDiff(): (args: Omit<FileDiffArgs, 'extended'>) => Promise<void> {
  const api = useApi();
  const client = useQueryClient();
  return useCallback((args) => prefetchFileDiff(client, args, api), [api, client]);
}

export interface SetViewedArgs {
  reviewId: string;
  snapshotId: string;
  path: string;
  viewed: boolean;
}

/** One mark's place in each cached list of the round, so it can be put back on its own. */
interface ViewedContext {
  before: Array<[QueryKey, Wire.FileChangeDto['viewed'] | undefined]>;
}

/** The list with one file's mark set to `mark`; a list without the file is returned as it is. */
function withMark(list: Wire.FileChangeListDto, path: string, mark: Wire.FileChangeDto['viewed']): Wire.FileChangeListDto {
  return { ...list, files: list.files.map((file) => (file.path === path ? { ...file, viewed: mark } : file)) };
}

/**
 * Every mark is written in the order it was made, one after another: two
 * calls for the same file would otherwise race, and the later answer could be
 * the earlier request. The ticks still move at once.
 */
const VIEWED_SCOPE = { id: 'git-review:viewed' } as const;
const VIEWED_KEY = [...gitReviewKeys.all, 'set-viewed'] as const;

/**
 * Marks a file viewed at its current version, or clears the mark. The tick
 * moves at once, in every cached list of the round, and the backend's answer
 * replaces it. A refusal puts back that one file's mark and says so, leaving
 * what other marks have shown since as it is. Either way the lists of every
 * round are read again: the mark applies to the latest round, which may not
 * be the one the call named. Only the last mark waiting reads: a read made
 * while another still queues behind it would answer without that mark and
 * put its tick back for as long as it waits.
 */
export function useSetViewed() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, SetViewedArgs, ViewedContext>({
    mutationKey: VIEWED_KEY,
    scope: VIEWED_SCOPE,
    mutationFn: async ({ reviewId, path, viewed }) => {
      unwrapApiResult(await api.gitReviewSetViewed(reviewId, path, viewed));
    },
    onMutate: async ({ reviewId, snapshotId, path, viewed }) => {
      const queryKey = gitReviewKeys.filesOfSnapshot(reviewId, snapshotId);
      // A read that is already on its way would land over the tick.
      await client.cancelQueries({ queryKey });
      const before = client
        .getQueriesData<Wire.FileChangeListDto>({ queryKey })
        .map(([key, list]): [QueryKey, Wire.FileChangeDto['viewed'] | undefined] => [
          key,
          list?.files.find((file) => file.path === path)?.viewed,
        ]);
      const mark: Wire.FileChangeDto['viewed'] = viewed ? 'yes' : 'no';
      client.setQueriesData<Wire.FileChangeListDto>({ queryKey }, (list) => list && withMark(list, path, mark));
      return { before };
    },
    onError: (error, { viewed, path }, context) => {
      for (const [queryKey, mark] of context?.before ?? []) {
        if (mark !== undefined) {
          client.setQueryData<Wire.FileChangeListDto>(queryKey, (list) => list && withMark(list, path, mark));
        }
      }
      toast.error(viewed ? "Couldn't mark that file viewed" : "Couldn't clear that file's viewed mark", {
        message: error.message,
      });
    },
    onSettled: (_result, _error, { reviewId }) => {
      // This mark is still counted while it settles.
      if (client.isMutating({ mutationKey: VIEWED_KEY }) > 1) return undefined;
      return invalidate(client, [gitReviewKeys.filesOf(reviewId)]);
    },
  });
}

/**
 * Whether `key` is a diff of this round, under whatever options: the backend
 * counts a file for the round from any look at it, so each one can teach.
 */
function isDiffOfRound(key: QueryKey, reviewId: string, snapshotId: string): boolean {
  const [, kind, keyReview, keySnapshot] = key;
  return kind === 'diff' && keyReview === reviewId && keySnapshot === snapshotId;
}

/**
 * Line counts of a file the round could not afford to measure arrive when its
 * diff is first read. While the review says its totals are not complete, the
 * review and the round's file lists are read again once diffs stop arriving,
 * so the toolbar's totals and the columns' headers catch up with what the
 * backend has learned.
 */
export function useStatsRefresh(reviewId: string, snapshotId: string | null, statsComplete: boolean | undefined): void {
  const client = useQueryClient();
  useEffect(() => {
    if (statsComplete !== false || snapshotId === null) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const unsubscribe = client.getQueryCache().subscribe((event) => {
      if (event.type !== 'updated' || event.action.type !== 'success') return;
      if (!isDiffOfRound(event.query.queryKey, reviewId, snapshotId)) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        void invalidate(client, [gitReviewKeys.review(reviewId), gitReviewKeys.filesOfSnapshot(reviewId, snapshotId)]);
      }, STATS_REFRESH_MS);
    });
    return () => {
      unsubscribe();
      clearTimeout(timer);
    };
  }, [client, reviewId, snapshotId, statsComplete]);
}
