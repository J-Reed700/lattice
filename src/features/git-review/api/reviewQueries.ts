import {
  keepPreviousData,
  queryOptions,
  useMutation,
  useQueries,
  useQuery,
  useQueryClient,
  type QueryClient,
} from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type { ApiClient } from '@/lib/api';
import type * as Wire from '@/lib/bindings';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { reviewDeleted, reviewListed, snapshotChanged } from './invalidation';
import { gitReviewKeys } from './keys';

import type { DomainComparisonSpecDto, ReviewLensDto } from './reviewTypes';

/** Refs and commits a picker lists; the picker's own search narrows them from here. */
const REF_LIMIT = 300;
export const COMMIT_LIMIT = 200;

/** The reads' error type: what `unwrapApiResult` throws, which has an `ApiError`'s fields. */
type Failure = ApiError;

/**
 * Every read here asks the local backend, and what it refuses it refuses the
 * same way again (a folder that is no repository, a review that is gone, a
 * glob that does not compile), so none is tried again: the default's three
 * retries would show the reason seven seconds late.
 */
const LOCAL_READ = { retry: false } as const;

// Repository & review reads -------------------------------------------------

/**
 * One folder, opened as a repository. A folder that is none is asked about
 * once while its answer is kept, not on every visit to the start screen:
 * every refusal is recorded in the diagnostics, so asking again is noise.
 * (Choosing a folder asks again; that is a request, not a visit.)
 */
export const repositoryQueryOptions = (path: string, api: ApiClient) =>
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
export function useCommits(root: string | null, head: string, limit = COMMIT_LIMIT, enabled = true) {
  const api = useApi();
  return useQuery<Wire.CommitSummaryDto[], Failure>({
    queryKey: gitReviewKeys.commits(root ?? '', head, limit),
    queryFn: async () => unwrapApiResult(await api.gitReviewListCommits(root ?? '', head, { limit })),
    placeholderData: (previousData, previousQuery) =>
      previousQuery?.queryKey[2] === (root ?? '') && previousQuery?.queryKey[3] === head
        ? previousData
        : undefined,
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

// Review writes -------------------------------------------------------------

export interface CreateReviewArgs {
  root: string | null;
  comparison: DomainComparisonSpecDto;
  /** Left out, the backend names it from the comparison. */
  title?: string | null;
  /** Optional initial lens; omitted uses the default Auto lens. */
  lens?: ReviewLensDto | null;
}

/** Creating a review adds to the lists and gives the review a detail entry. */
export function useCreateReview() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.GitReviewDto, Failure, CreateReviewArgs>({
    mutationFn: async ({ root, comparison, title, lens }) =>
      unwrapApiResult(
        await (lens !== undefined
          ? api.gitReviewCreate(root, comparison, title, lens)
          : api.gitReviewCreate(root, comparison, title)),
      ),
    onSuccess: (created) => reviewListed(client, created.id),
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
    onSuccess: (_result, { reviewId }) => reviewListed(client, reviewId),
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
    onSuccess: (_result, { reviewId }) => reviewListed(client, reviewId),
  });
}

/**
 * A deleted review has nothing left to read, so its own entries are marked
 * stale without being fetched again (the page showing it is about to
 * leave), and the files and diffs nothing is showing are dropped. The ones
 * the page still shows go once it has left and their time is up: removing
 * them under it would read them again. Its chats go with it when asked, so
 * the conversation lists and the tangents on code change too.
 */
export function useDeleteReview() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { reviewId: string; withConversations: boolean }>({
    mutationFn: async ({ reviewId, withConversations }) => {
      unwrapApiResult(await api.gitReviewDelete(reviewId, withConversations));
    },
    onSuccess: (_result, { reviewId, withConversations }) => reviewDeleted(client, reviewId, withConversations),
  });
}

/** A new snapshot of the same review: its detail is the answer, and its file lists and the review lists are read again. */
function onSnapshotChanged(client: QueryClient, outcome: Wire.RefreshOutcomeDto) {
  const reviewId = outcome.review.id;
  client.setQueryData(gitReviewKeys.review(reviewId), outcome.review);
  return snapshotChanged(client, reviewId);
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
