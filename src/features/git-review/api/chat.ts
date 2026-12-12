import { useMutation, useQuery, useQueryClient, type QueryClient, type QueryKey } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

import { discussionKeys } from './discussions';
import { gitReviewKeys, useFileDiff } from './queries';
import { readableDisk, readableSide, type ReadableText, type ReferenceSource } from '../model/reference';

import type { HandoffScope } from '../model/handoff';

/**
 * What the chat column reads and writes in the backend (design §10, §12.7):
 * the review's own conversations are Chat's to cache, so only what belongs to
 * the review is here. The texts a handoff, an export and "Review with AI"
 * produce are composed by the backend and only passed on.
 */

type Failure = ApiError;

const LOCAL = { retry: false } as const;

/** The reads the chat column adds to the review's cache: a file at a commit, and a file as the folder holds it. */
export const reviewChatKeys = {
  fileAt: (reviewId: string, path: string, commit: string) =>
    [...gitReviewKeys.all, 'file-at', reviewId, path, commit] as const,
  diskFile: (root: string, path: string) => [...gitReviewKeys.all, 'disk-file', root, path] as const,
};

const invalidate = async (client: QueryClient, keys: readonly QueryKey[]): Promise<void> => {
  await Promise.all(keys.map((queryKey) => client.invalidateQueries({ queryKey })));
};

// Writes ---------------------------------------------------------------------

/**
 * Files a conversation under a review. The conversation's own record gains
 * its `reviewId`, and the review's thread list is read again to show it.
 */
export function useBindReviewConversation() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { conversationId: string; reviewId: string }>({
    mutationFn: async ({ conversationId, reviewId }) => {
      unwrapApiResult(await api.gitReviewBindConversation(conversationId, reviewId));
    },
    onSuccess: (_result, { conversationId }) =>
      invalidate(client, [conversationKeys.detail(conversationId), conversationKeys.lists]),
    ...LOCAL,
  });
}

/**
 * The text of a handoff and the comments it carries. A read, run when asked:
 * nothing is marked sent until the message that carries it goes.
 */
export function useComposeHandoff() {
  const api = useApi();
  return useMutation<Wire.HandoffDto, Failure, { reviewId: string; scope: HandoffScope }>({
    mutationFn: async ({ reviewId, scope }) => unwrapApiResult(await api.gitReviewComposeHandoff(reviewId, scope)),
    ...LOCAL,
  });
}

/**
 * Marks comments sent. They leave the "unsent" count of the review and the
 * lists that show it, and their discussions are read again for the mark.
 */
export function useMarkSent() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation<void, Failure, { reviewId: string; commentIds: string[] }>({
    mutationFn: async ({ commentIds }) => {
      unwrapApiResult(await api.gitReviewMarkSent(commentIds));
    },
    onSuccess: (_result, { reviewId }) =>
      invalidate(client, [discussionKeys.of(reviewId), gitReviewKeys.review(reviewId), gitReviewKeys.reviewLists]),
    ...LOCAL,
  });
}

/** The message "Review with AI" sends, composed for the files the filter shows. */
export function useComposeAiPass() {
  const api = useApi();
  return useMutation<string, Failure, { reviewId: string; filter: Wire.FilterDto }>({
    mutationFn: async ({ reviewId, filter }) => unwrapApiResult(await api.gitReviewComposeAiPass(reviewId, filter)),
    ...LOCAL,
  });
}

/** The review's comments as Markdown, for the clipboard or a file. */
export function useExportMarkdown() {
  const api = useApi();
  return useMutation<string, Failure, { reviewId: string; scope: HandoffScope }>({
    mutationFn: async ({ reviewId, scope }) => unwrapApiResult(await api.gitReviewExportMarkdown(reviewId, scope)),
    ...LOCAL,
  });
}

// Read-only versions ---------------------------------------------------------

/** A reference's text as a read-only column shows it. */
export type ReferenceText =
  | { status: 'loading' }
  | { status: 'error'; message: string }
  | ({ status: 'ready' } & ReadableText);

/** Diffs are keyed on the options the strip reads them with. */
interface ReferenceScope {
  reviewId: string;
  /** The repository, for a file read from disk; `null` for a review that has none. */
  root: string | null;
  options: Wire.DiffOptionsDto;
}

/**
 * The text a read-only column shows: another round's side from that round's
 * diff, a file at a commit, or the file as the folder holds it. Only the
 * source asked for is read.
 */
export function useReferenceText(source: ReferenceSource | null, { reviewId, root, options }: ReferenceScope): ReferenceText {
  const api = useApi();
  const snapshot = source?.kind === 'snapshot' ? source : null;
  const commit = source?.kind === 'commit' ? source : null;
  const disk = source?.kind === 'disk' ? source : null;

  const diff = useFileDiff({
    reviewId,
    snapshotId: snapshot?.snapshotId ?? '',
    path: snapshot?.path ?? '',
    options,
    enabled: snapshot !== null,
  });
  const atCommit = useQuery<Wire.FileSideDto, Failure>({
    queryKey: reviewChatKeys.fileAt(reviewId, commit?.path ?? '', commit?.commit ?? ''),
    queryFn: async () => unwrapApiResult(await api.gitReviewFileAt(reviewId, commit?.path ?? '', commit?.commit ?? '')),
    enabled: commit !== null,
    // A commit's files never change.
    staleTime: Infinity,
    ...LOCAL,
  });
  const onDisk = useQuery<Wire.ExplorerFileDto, Failure>({
    queryKey: reviewChatKeys.diskFile(root ?? '', disk?.path ?? ''),
    queryFn: async () => unwrapApiResult(await api.explorerReadFile(root ?? '', disk?.path ?? '')),
    enabled: disk !== null && root !== null,
    ...LOCAL,
  });

  if (snapshot) {
    if (diff.isError) return { status: 'error', message: diff.error.message };
    if (!diff.data) return { status: 'loading' };
    return { status: 'ready', ...readableSide(snapshot.side === 'base' ? diff.data.base : diff.data.head) };
  }
  if (commit) {
    if (atCommit.isError) return { status: 'error', message: atCommit.error.message };
    if (!atCommit.data) return { status: 'loading' };
    return { status: 'ready', ...readableSide(atCommit.data) };
  }
  if (disk) {
    if (root === null) return { status: 'error', message: 'This review has no folder on this computer to read from.' };
    if (onDisk.isError) return { status: 'error', message: onDisk.error.message };
    if (!onDisk.data) return { status: 'loading' };
    return { status: 'ready', ...readableDisk(onDisk.data) };
  }
  return { status: 'loading' };
}
