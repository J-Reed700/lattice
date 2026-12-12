import { useCallback, useEffect } from 'react';

import {
  keepPreviousData,
  queryOptions,
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { VaultAPI, type ApiClient } from '@/lib/api';
import type * as Wire from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { toast } from '@/stores/toastStore';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { DEFAULT_DIFF_OPTIONS } from '../model/diffOptions';

const ALL = ['git-review'] as const;

/**
 * Every cached read of Review, by what it reads. The prefixes (`reviewLists`,
 * `filesOf`, …) exist so a write can name all the entries it makes stale.
 */
export const gitReviewKeys = {
  all: ALL,
  repositories: [...ALL, 'repository'] as const,
  repository: (path: string) => [...ALL, 'repository', path] as const,
  refsAll: [...ALL, 'refs'] as const,
  refs: (root: string, query: string) => [...ALL, 'refs', root, query] as const,
  commitsAll: [...ALL, 'commits'] as const,
  commits: (root: string, head: string) => [...ALL, 'commits', root, head] as const,
  reviewLists: [...ALL, 'reviews'] as const,
  reviews: (root: string | null) => [...ALL, 'reviews', root] as const,
  review: (reviewId: string) => [...ALL, 'review', reviewId] as const,
  filesAll: [...ALL, 'files'] as const,
  filesOf: (reviewId: string) => [...ALL, 'files', reviewId] as const,
  filesOfSnapshot: (reviewId: string, snapshotId: string) => [...ALL, 'files', reviewId, snapshotId] as const,
  files: (reviewId: string, snapshotId: string, filter: Wire.FilterDto) =>
    [...ALL, 'files', reviewId, snapshotId, filter] as const,
  diffsOf: (reviewId: string) => [...ALL, 'diff', reviewId] as const,
  diff: (reviewId: string, snapshotId: string, path: string, options: Wire.DiffOptionsDto, extended: boolean) =>
    [...ALL, 'diff', reviewId, snapshotId, path, options, extended] as const,
  presetsAll: [...ALL, 'presets'] as const,
  presets: (root: string | null) => [...ALL, 'presets', root] as const,
  repositorySettingsAll: [...ALL, 'repository-settings'] as const,
  repositorySettings: (root: string) => [...ALL, 'repository-settings', root] as const,
};

/** Refs and commits a picker lists; the picker's own search narrows them from here. */
const REF_LIMIT = 300;
const COMMIT_LIMIT = 200;

/**
 * A snapshot's diff never changes, so it never goes stale. It carries both
 * whole texts, so an idle one is dropped after ten minutes rather than the
 * half hour other reads keep.
 */
const DIFF_GC_MS = 10 * 60_000;

/** The reads' error type: what `unwrapApiResult` throws, which has an `ApiError`'s fields. */
type Failure = ApiError;

/**
 * Every read here asks the local backend, and what it refuses it refuses the
 * same way again (a folder that is no repository, a review that is gone, a
 * glob that does not compile), so none is tried again: the default's three
 * retries would show the reason seven seconds late.
 */
const LOCAL_READ = { retry: false } as const;

// Reads ---------------------------------------------------------------------

/**
 * One folder, opened as a repository. A folder that is none is asked about
 * once while its answer is kept, not on every visit to the start screen:
 * every refusal is recorded in the diagnostics, so asking again is noise.
 * (Choosing a folder asks again; that is a request, not a visit.)
 */
export const repositoryQueryOptions = (path: string, api: ApiClient = VaultAPI) =>
  queryOptions<Wire.GitRepositoryDto, Failure>({
    queryKey: gitReviewKeys.repository(path),
    queryFn: async () => unwrapApiResult(await api.gitReviewOpenRepository(path)),
    ...LOCAL_READ,
    retryOnMount: false,
    staleTime: 30_000,
  });

/** One folder, as a repository; idle until there is a path. */
export function useRepository(path: string | null) {
  const api = useApi();
  return useQuery({ ...repositoryQueryOptions(path ?? '', api), enabled: path !== null });
}

/** One result per path, in the same order; those that are not repositories carry an error. */
export function useRepositories(paths: readonly string[]) {
  const api = useApi();
  return useQueries({ queries: paths.map((path) => repositoryQueryOptions(path, api)) });
}

/**
 * The repository's refs matching `query`, for the comparison picker. A
 * repository can have more refs than one read returns, so the picker asks
 * for what is typed; the list that was showing stays until the answer lands.
 */
export function useRefs(root: string | null, query = '', enabled = true) {
  const api = useApi();
  return useQuery<Wire.RefSummaryDto[], Failure>({
    queryKey: gitReviewKeys.refs(root ?? '', query),
    queryFn: async () =>
      unwrapApiResult(await api.gitReviewListRefs(root ?? '', query === '' ? null : query, REF_LIMIT)),
    enabled: enabled && root !== null,
    placeholderData: keepPreviousData,
    staleTime: 15_000,
    ...LOCAL_READ,
  });
}

/** The commits reachable from `head`, newest first. */
export function useCommits(root: string | null, head: string, enabled = true) {
  const api = useApi();
  return useQuery<Wire.CommitSummaryDto[], Failure>({
    queryKey: gitReviewKeys.commits(root ?? '', head),
    queryFn: async () => unwrapApiResult(await api.gitReviewListCommits(root ?? '', head, { limit: COMMIT_LIMIT })),
    enabled: enabled && root !== null && head !== '',
    staleTime: 15_000,
    ...LOCAL_READ,
  });
}

/**
 * Saved reviews, most recently updated first: one repository's, or all of
 * them for `null`. Counts move whenever a review is refreshed, so the list
 * is read again each time it is shown.
 */
export function useReviews(root: string | null) {
  const api = useApi();
  return useQuery<Wire.GitReviewSummaryDto[], Failure>({
    queryKey: gitReviewKeys.reviews(root),
    queryFn: async () => unwrapApiResult(await api.gitReviewList(root)),
    staleTime: 0,
    ...LOCAL_READ,
  });
}

/** A review with its latest snapshot and whether the repository has moved since. Read again when the page opens. */
export function useReview(reviewId: string | null) {
  const api = useApi();
  return useQuery<Wire.GitReviewDto, Failure>({
    queryKey: gitReviewKeys.review(reviewId ?? ''),
    queryFn: async () => unwrapApiResult(await api.gitReviewGet(reviewId ?? '')),
    enabled: reviewId !== null,
    staleTime: 0,
    ...LOCAL_READ,
  });
}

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
  api: ApiClient = VaultAPI,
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
  api: ApiClient = VaultAPI,
): Promise<void> {
  return queryClient.prefetchQuery(fileDiffQueryOptions(args, api));
}

/** `prefetchFileDiff` through the page's own API and cache, so a view needs neither the singleton nor the client. */
export function usePrefetchFileDiff(): (args: Omit<FileDiffArgs, 'extended'>) => Promise<void> {
  const api = useApi();
  const client = useQueryClient();
  return useCallback((args) => prefetchFileDiff(client, args, api), [api, client]);
}

/** The presets that apply to a repository: its own and the ones for every repository. */
export function usePresets(root: string | null, enabled = true) {
  const api = useApi();
  return useQuery<Wire.PresetDto[], Failure>({
    queryKey: gitReviewKeys.presets(root),
    queryFn: async () => unwrapApiResult(await api.gitReviewPresets(root)),
    enabled,
    ...LOCAL_READ,
  });
}

/** What Review keeps for a repository: its default base, its generated-file globs, the preset last applied. */
export function useRepositorySettings(root: string | null) {
  const api = useApi();
  return useQuery<Wire.RepositorySettingsDto, Failure>({
    queryKey: gitReviewKeys.repositorySettings(root ?? ''),
    queryFn: async () => unwrapApiResult(await api.gitReviewRepositorySettings(root ?? '')),
    enabled: root !== null,
    ...LOCAL_READ,
  });
}

// Writes --------------------------------------------------------------------
//
// Each write names every entry it makes stale (design §12.7). Discussions and
// the staleness banner arrive with later steps, with their own rows.

const invalidate = async (
  client: QueryClient,
  keys: readonly QueryKey[],
  refetchType: 'active' | 'none' = 'active',
): Promise<void> => {
  await Promise.all(keys.map((queryKey) => client.invalidateQueries({ queryKey, refetchType })));
};

export interface CreateReviewArgs {
  root: string;
  comparison: Wire.ComparisonSpecDto;
  /** Left out, the backend names it from the comparison. */
  title?: string | null;
}

/** Creating a review adds to the lists and gives the review a detail entry. */
export function useCreateReview() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.GitReviewDto, Failure, CreateReviewArgs>({
    mutationFn: async ({ root, comparison, title }) =>
      unwrapApiResult(await api.gitReviewCreate(root, comparison, title)),
    onSuccess: (created) => invalidate(client, [gitReviewKeys.reviewLists, gitReviewKeys.review(created.id)]),
  });
}

/** A review's title, in the lists and in its own detail. */
export function useRenameReview() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { reviewId: string; title: string }>({
    mutationFn: async ({ reviewId, title }) => {
      unwrapApiResult(await api.gitReviewRename(reviewId, title));
    },
    onSuccess: (_result, { reviewId }) =>
      invalidate(client, [gitReviewKeys.reviewLists, gitReviewKeys.review(reviewId)]),
  });
}

/** Marks a review done, or opens it again. */
export function useSetReviewState() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { reviewId: string; state: Wire.GitReviewSummaryDto['state'] }>({
    mutationFn: async ({ reviewId, state }) => {
      unwrapApiResult(await api.gitReviewSetState(reviewId, state));
    },
    onSuccess: (_result, { reviewId }) =>
      invalidate(client, [gitReviewKeys.reviewLists, gitReviewKeys.review(reviewId)]),
  });
}

/**
 * A deleted review has nothing left to read, so its own entries are marked
 * stale without being fetched again (the page showing it is about to
 * leave), and the files and diffs nothing is showing are dropped. The ones
 * the page still shows go once it has left and their time is up: removing
 * them under it would read them again. Its chats go with it when asked, so
 * the conversation lists change too.
 */
export function useDeleteReview() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { reviewId: string; withConversations: boolean }>({
    mutationFn: async ({ reviewId, withConversations }) => {
      unwrapApiResult(await api.gitReviewDelete(reviewId, withConversations));
    },
    onSuccess: async (_result, { reviewId, withConversations }) => {
      const lists = [gitReviewKeys.reviewLists, ...(withConversations ? [conversationKeys.lists] : [])];
      client.removeQueries({ queryKey: gitReviewKeys.filesOf(reviewId), type: 'inactive' });
      client.removeQueries({ queryKey: gitReviewKeys.diffsOf(reviewId), type: 'inactive' });
      await Promise.all([invalidate(client, lists), invalidate(client, [gitReviewKeys.review(reviewId)], 'none')]);
    },
  });
}

/** A new snapshot of the same review: its detail and file lists are read again, and the lists of reviews carry its counts. */
function onSnapshotChanged(client: QueryClient, outcome: Wire.RefreshOutcomeDto) {
  const reviewId = outcome.review.id;
  client.setQueryData(gitReviewKeys.review(reviewId), outcome.review);
  return invalidate(client, [gitReviewKeys.review(reviewId), gitReviewKeys.filesOf(reviewId), gitReviewKeys.reviewLists]);
}

/** Resolves the comparison again into a new snapshot. */
export function useRefreshReview() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.RefreshOutcomeDto, Failure, { reviewId: string }>({
    mutationFn: async ({ reviewId }) => unwrapApiResult(await api.gitReviewRefresh(reviewId)),
    onSuccess: (outcome) => onSnapshotChanged(client, outcome),
  });
}

/** Compares something else: a new snapshot of the same review. */
export function useSetComparison() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.RefreshOutcomeDto, Failure, { reviewId: string; comparison: Wire.ComparisonSpecDto }>({
    mutationFn: async ({ reviewId, comparison }) =>
      unwrapApiResult(await api.gitReviewSetComparison(reviewId, comparison)),
    onSuccess: (outcome) => onSnapshotChanged(client, outcome),
  });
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
const VIEWED_KEY = [...ALL, 'set-viewed'] as const;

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

/** How long diffs go quiet before the totals they taught the backend are read. */
const STATS_REFRESH_MS = 1000;

/** Whether `key` is a diff of this round read with the options the backend measures lines with. */
function isMeasuringDiff(key: QueryKey, reviewId: string, snapshotId: string): boolean {
  const [, kind, keyReview, keySnapshot, , options] = key;
  const { whitespace, eol } = (options ?? {}) as Partial<Wire.DiffOptionsDto>;
  return (
    kind === 'diff' &&
    keyReview === reviewId &&
    keySnapshot === snapshotId &&
    whitespace === DEFAULT_DIFF_OPTIONS.whitespace &&
    eol === DEFAULT_DIFF_OPTIONS.eol
  );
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
      if (!isMeasuringDiff(event.query.queryKey, reviewId, snapshotId)) return;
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

export interface SavePresetArgs {
  /** `null` makes a new preset; an id replaces that one. */
  id: string | null;
  /** `null` keeps it available in every repository. */
  root: string | null;
  name: string;
  filter: Wire.FilterDto;
}

/**
 * Presets and their order. A preset for every repository shows in each
 * repository's list, so every list is read again, not only one root's. The
 * file list is keyed on the filter in use, so applying a preset reads it by
 * key; nothing cached under another filter changes.
 */
export function useSavePreset() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.PresetDto, Failure, SavePresetArgs>({
    mutationFn: async (preset) => unwrapApiResult(await api.gitReviewSavePreset(preset)),
    onSuccess: () => invalidate(client, [gitReviewKeys.presetsAll]),
  });
}

/** A repository whose last-applied preset is deleted forgets it, so the settings are read again too. */
export function useDeletePreset() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { id: string }>({
    mutationFn: async ({ id }) => {
      unwrapApiResult(await api.gitReviewDeletePreset(id));
    },
    onSuccess: () => invalidate(client, [gitReviewKeys.presetsAll, gitReviewKeys.repositorySettingsAll]),
  });
}

/** The list in the order of `ids`; a preset they leave out keeps its place after the rest. */
function inOrder(presets: Wire.PresetDto[], ids: readonly string[]): Wire.PresetDto[] {
  const rank = (preset: Wire.PresetDto) => {
    const at = ids.indexOf(preset.id);
    return at < 0 ? ids.length : at;
  };
  return [...presets].sort((a, b) => rank(a) - rank(b));
}

/**
 * The list a repository shows, in the order of `ids`. The new order shows at
 * once, and the backend's answer replaces it; a refusal puts the old order back.
 */
export function useReorderPresets() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { root: string | null; ids: string[] }, { before: Wire.PresetDto[] | undefined }>({
    mutationFn: async ({ root, ids }) => {
      unwrapApiResult(await api.gitReviewReorderPresets(root, ids));
    },
    onMutate: async ({ root, ids }) => {
      const queryKey = gitReviewKeys.presets(root);
      // A read already on its way would land over the new order.
      await client.cancelQueries({ queryKey });
      const before = client.getQueryData<Wire.PresetDto[]>(queryKey);
      client.setQueryData<Wire.PresetDto[]>(queryKey, (presets) => presets && inOrder(presets, ids));
      return { before };
    },
    onError: (_error, { root }, context) => {
      if (context?.before) client.setQueryData<Wire.PresetDto[]>(gitReviewKeys.presets(root), context.before);
    },
    onSettled: () => invalidate(client, [gitReviewKeys.presetsAll]),
  });
}

/**
 * A repository's default base and generated-file globs. Both change what a
 * repository reports (its default branch) and how its files are classed, so
 * the repository reads and every file list are read again.
 */
export function useSetRepositorySettings() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.RepositorySettingsDto, Failure, Wire.RepositorySettingsDto>({
    mutationFn: async (settings) => unwrapApiResult(await api.gitReviewSetRepositorySettings(settings)),
    onSuccess: (saved) =>
      invalidate(client, [
        gitReviewKeys.repositorySettings(saved.root),
        gitReviewKeys.repositories,
        gitReviewKeys.filesAll,
      ]),
  });
}

export interface RememberPresetArgs {
  /** The settings as they stand: everything but the preset is kept as it is. */
  settings: Wire.RepositorySettingsDto;
  presetId: string;
}

/**
 * Remembers the preset a repository's filter bar last applied, so the next
 * review there opens through it. Only that setting changes, so only the
 * settings are read again.
 */
export function useRememberPreset() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.RepositorySettingsDto, Failure, RememberPresetArgs>({
    mutationFn: async ({ settings, presetId }) =>
      unwrapApiResult(await api.gitReviewSetRepositorySettings({ ...settings, lastPresetId: presetId })),
    onSuccess: (saved) => invalidate(client, [gitReviewKeys.repositorySettings(saved.root)]),
  });
}
