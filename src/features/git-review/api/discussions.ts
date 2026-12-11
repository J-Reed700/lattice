import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { gitReviewKeys } from './queries';

/**
 * Review's discussions and the rounds' interdiff (design §9.2, §12.7): reads,
 * and the writes with the entries each makes stale. Discussions are the
 * backend's, so a write is put in the cache from the answer where it gives
 * one and every list is read again behind it.
 */

type Failure = ApiError;

/** Every read asks the local backend, and what it refuses it refuses again. */
const LOCAL_READ = { retry: false } as const;

/** A snapshot's interdiff never changes; it carries two whole texts, so an idle one goes after ten minutes. */
const INTERDIFF_GC_MS = 10 * 60_000;

export const discussionKeys = {
  /** Every discussion list of one review: all of it, and each file's. */
  of: (reviewId: string) => [...gitReviewKeys.all, 'discussions', reviewId] as const,
  list: (reviewId: string, path: string | null) => [...gitReviewKeys.all, 'discussions', reviewId, path] as const,
  interdiff: (
    reviewId: string,
    path: string,
    fromSequence: number,
    latestSequence: number,
    options: Wire.DiffOptionsDto,
    extended: boolean,
  ) => [...gitReviewKeys.all, 'interdiff', reviewId, path, fromSequence, latestSequence, options, extended] as const,
};

// Reads ---------------------------------------------------------------------

/** The review's discussions, or those on one file (`path`). Idle without a review. */
export function useDiscussions(reviewId: string | null, path: string | null = null, enabled = true) {
  const api = useApi();
  return useQuery<Wire.DiscussionDto[], Failure>({
    queryKey: discussionKeys.list(reviewId ?? '', path),
    queryFn: async () => unwrapApiResult(await api.gitReviewDiscussions(reviewId ?? '', path)),
    enabled: enabled && reviewId !== null,
    ...LOCAL_READ,
  });
}

export interface InterdiffArgs {
  reviewId: string;
  path: string;
  /** The round the file is compared from: its head then against its head in the latest round. */
  fromSequence: number;
  /** The latest round, which the answer is for: a refresh makes a new round and so a new entry. */
  latestSequence: number;
  /** How whitespace and line endings count, as for the round's own diff: another setting is another diff. */
  options: Wire.DiffOptionsDto;
  /** Reads past the usual size limit, once ("Load anyway"), as the round's own diff does. */
  extended?: boolean;
  enabled?: boolean;
}

/** One file's change between round `fromSequence` and the latest round. */
export function useInterdiff({
  reviewId,
  path,
  fromSequence,
  latestSequence,
  options,
  extended = false,
  enabled = true,
}: InterdiffArgs) {
  const api = useApi();
  return useQuery<Wire.FileDiffDto, Failure>({
    queryKey: discussionKeys.interdiff(reviewId, path, fromSequence, latestSequence, options, extended),
    queryFn: async () => unwrapApiResult(await api.gitReviewInterdiff(reviewId, path, fromSequence, options, extended)),
    enabled,
    staleTime: Infinity,
    gcTime: INTERDIFF_GC_MS,
    ...LOCAL_READ,
  });
}

// Writes --------------------------------------------------------------------
//
// A write to a discussion changes the lists, the counts the file list shows
// for each file, and the totals on the review (design §12.7).

const invalidateAll = async (client: QueryClient, keys: readonly QueryKey[]): Promise<void> => {
  await Promise.all(keys.map((queryKey) => client.invalidateQueries({ queryKey })));
};

const discussionEffects = (client: QueryClient, reviewId: string) =>
  invalidateAll(client, [discussionKeys.of(reviewId), gitReviewKeys.filesOf(reviewId), gitReviewKeys.review(reviewId)]);

/** Whether a list holds the discussions on `path`: one file's does, and so does the whole review's (a `null` path in its key). */
const listCovers = (key: QueryKey, path: string): boolean => {
  const [, , , scope] = key;
  return scope === null || scope === path;
};

/** Puts a discussion the backend answered with into the lists that cover its file, replacing the one it was or adding it. */
function putDiscussion(client: QueryClient, reviewId: string, discussion: Wire.DiscussionDto): void {
  for (const [key, list] of client.getQueriesData<Wire.DiscussionDto[]>({ queryKey: discussionKeys.of(reviewId) })) {
    if (!list || !listCovers(key, discussion.anchor.path)) continue;
    const next = list.some((entry) => entry.id === discussion.id)
      ? list.map((entry) => (entry.id === discussion.id ? discussion : entry))
      : [...list, discussion];
    client.setQueryData<Wire.DiscussionDto[]>(key, next);
  }
}

type Kind = Wire.CommentDto['kind'];

export interface AddDiscussionArgs {
  reviewId: string;
  anchor: Wire.AnchorDto;
  kind: Kind;
  body: string;
  suggestion: string | null;
}

/** Starts a discussion. The composer shows a refusal beside the text it keeps, so nothing is said here. */
export function useAddDiscussion() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.DiscussionDto, Failure, AddDiscussionArgs>({
    mutationFn: async ({ reviewId, anchor, kind, body, suggestion }) =>
      unwrapApiResult(await api.gitReviewAddDiscussion(reviewId, anchor, kind, body, suggestion)),
    onSuccess: async (discussion, { reviewId }) => {
      putDiscussion(client, reviewId, discussion);
      await discussionEffects(client, reviewId);
    },
  });
}

export interface AddCommentArgs {
  reviewId: string;
  discussionId: string;
  kind: Kind;
  body: string;
  suggestion: string | null;
}

/** A reply. */
export function useAddComment() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.DiscussionDto, Failure, AddCommentArgs>({
    mutationFn: async ({ discussionId, kind, body, suggestion }) =>
      unwrapApiResult(await api.gitReviewAddComment(discussionId, kind, body, suggestion)),
    onSuccess: async (discussion, { reviewId }) => {
      putDiscussion(client, reviewId, discussion);
      await discussionEffects(client, reviewId);
    },
  });
}

export interface EditCommentArgs {
  reviewId: string;
  commentId: string;
  kind: Kind | null;
  body: string | null;
  /** Whether to keep, remove or replace the suggestion; `null` keeps it. */
  suggestion: Wire.SuggestionEditDto | null;
}

export function useEditComment() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.DiscussionDto, Failure, EditCommentArgs>({
    mutationFn: async ({ commentId, kind, body, suggestion }) =>
      unwrapApiResult(await api.gitReviewEditComment(commentId, { kind, body, suggestion })),
    onSuccess: async (discussion, { reviewId }) => {
      putDiscussion(client, reviewId, discussion);
      await discussionEffects(client, reviewId);
    },
  });
}

/** What a list held before an optimistic change, to put back if the backend refuses it. */
interface Before {
  lists: Array<[QueryKey, Wire.DiscussionDto[] | undefined]>;
}

/** Applies `change` to every cached list of the review at once, and remembers what they held. */
async function optimistically(
  client: QueryClient,
  reviewId: string,
  change: (list: Wire.DiscussionDto[]) => Wire.DiscussionDto[],
): Promise<Before> {
  const queryKey = discussionKeys.of(reviewId);
  // A read already on its way would land over the change.
  await client.cancelQueries({ queryKey });
  const lists = client.getQueriesData<Wire.DiscussionDto[]>({ queryKey });
  client.setQueriesData<Wire.DiscussionDto[]>({ queryKey }, (list) => list && change(list));
  return { lists };
}

function restore(client: QueryClient, before: Before | undefined): void {
  for (const [key, list] of before?.lists ?? []) client.setQueryData<Wire.DiscussionDto[]>(key, list);
}

export interface DeleteCommentArgs {
  reviewId: string;
  commentId: string;
}

/** Deletes a comment; the last one in a discussion takes the discussion with it. */
export function useDeleteComment() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, DeleteCommentArgs>({
    mutationFn: async ({ commentId }) => {
      unwrapApiResult(await api.gitReviewDeleteComment(commentId));
    },
    onError: (error) => toast.error("Couldn't delete the comment", { message: error.message }),
    onSettled: (_result, _error, { reviewId }) => discussionEffects(client, reviewId),
  });
}

export interface SetDiscussionStateArgs {
  reviewId: string;
  discussionId: string;
  state: Wire.DiscussionDto['state'];
}

/** Resolves a discussion or opens it again. It changes at once, and goes back if the backend refuses. */
export function useSetDiscussionState() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<Wire.DiscussionDto, Failure, SetDiscussionStateArgs, Before>({
    mutationFn: async ({ discussionId, state }) =>
      unwrapApiResult(await api.gitReviewSetDiscussionState(discussionId, state)),
    onMutate: ({ reviewId, discussionId, state }) =>
      optimistically(client, reviewId, (list) =>
        list.map((discussion) => (discussion.id === discussionId ? { ...discussion, state } : discussion)),
      ),
    onError: (error, { state }, before) => {
      restore(client, before);
      toast.error(state === 'resolved' ? "Couldn't resolve the discussion" : "Couldn't reopen the discussion", {
        message: error.message,
      });
    },
    onSuccess: (discussion, { reviewId }) => putDiscussion(client, reviewId, discussion),
    onSettled: (_result, _error, { reviewId }) => discussionEffects(client, reviewId),
  });
}

export interface DraftsArgs {
  reviewId: string;
  commentIds: string[];
}

/** The model's drafts become the reader's comments. They change at once, and go back if the backend refuses. */
export function useAcceptDrafts() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, DraftsArgs, Before>({
    mutationFn: async ({ commentIds }) => {
      unwrapApiResult(await api.gitReviewAcceptDrafts(commentIds));
    },
    onMutate: ({ reviewId, commentIds }) =>
      optimistically(client, reviewId, (list) =>
        list.map((discussion) => ({
          ...discussion,
          comments: discussion.comments.map((comment) =>
            commentIds.includes(comment.id) ? { ...comment, status: 'posted' as const } : comment,
          ),
        })),
      ),
    onError: (error, _args, before) => {
      restore(client, before);
      toast.error("Couldn't accept the drafts", { message: error.message });
    },
    onSettled: (_result, _error, { reviewId }) => discussionEffects(client, reviewId),
  });
}

/** The model's drafts are thrown away. */
export function useDismissDrafts() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, DraftsArgs>({
    mutationFn: async ({ commentIds }) => {
      unwrapApiResult(await api.gitReviewDismissDrafts(commentIds));
    },
    onError: (error) => toast.error("Couldn't dismiss the drafts", { message: error.message }),
    onSettled: (_result, _error, { reviewId }) => discussionEffects(client, reviewId),
  });
}
