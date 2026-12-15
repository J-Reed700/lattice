import { useMemo } from 'react';

import { skipToken, useMutation, useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { fetchConversationList } from '@/features/chat';
import type { ApiClient } from '@/lib/api';
import type * as Wire from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { unwrapApiResult } from '@/types/api/result';

import { toCodeTangent, toWireAnchor, type CodeAnchor, type CodeTangent, type CodeTangentSummary } from '../model/anchor';
import { surfaceFor } from '../model/surfaces';

/** Under the conversations' keys, so deleting a conversation reaches them (see `conversationKeys.codeTangents`). */
export const codeTangentKeys = {
  file: conversationKeys.codeTangentsOf,
  summaries: conversationKeys.codeTangentSummariesOf,
};

const NONE: readonly CodeTangent[] = [];
const NO_SUMMARIES: readonly CodeTangentSummary[] = [];

function tangentsOf(dtos: readonly Wire.ConversationTangentDto[]): CodeTangent[] {
  return dtos.flatMap((dto) => toCodeTangent(dto) ?? []);
}

/**
 * The tangents on one file, in file order, for the marks in its gutter and the
 * cards under its lines. Nothing is read while there is no file.
 */
export function useCodeTangents(
  root: string | null,
  path: string | null,
): { tangents: readonly CodeTangent[]; isPending: boolean } {
  const api = useApi();
  const query = useQuery({
    queryKey: codeTangentKeys.file(root ?? '', path ?? ''),
    queryFn: root && path
      ? async () => tangentsOf(unwrapApiResult(await api.listCodeTangents(root, path)))
      : skipToken,
    staleTime: 10_000,
  });
  const tangents = useMemo(() => query.data ?? NONE, [query.data]);
  return { tangents, isPending: Boolean(root && path) && query.isPending };
}

/**
 * How many tangents each file of a repository has, for the lists of files, in
 * one read instead of one per file. Nothing is read while there is no folder.
 */
export function useCodeTangentSummaries(root: string | null): { summaries: readonly CodeTangentSummary[]; isPending: boolean } {
  const api = useApi();
  const query = useQuery({
    queryKey: codeTangentKeys.summaries(root ?? ''),
    queryFn: root ? async () => unwrapApiResult(await api.listCodeTangentSummaries(root)) : skipToken,
    staleTime: 10_000,
  });
  return { summaries: query.data ?? NO_SUMMARIES, isPending: Boolean(root) && query.isPending };
}

/** Refreshes what a tangent's answers change: its file's list, the counts of the lists of files, and the list its parent holds. */
export function refreshCodeTangent(queryClient: QueryClient, tangent: Pick<CodeTangent, 'anchor' | 'parentId'>): void {
  void queryClient.invalidateQueries({ queryKey: codeTangentKeys.file(tangent.anchor.root, tangent.anchor.path) });
  void queryClient.invalidateQueries({ queryKey: codeTangentKeys.summaries(tangent.anchor.root) });
  void queryClient.invalidateQueries({ queryKey: conversationKeys.tangents(tangent.parentId) });
}

/**
 * The thread a tangent on `anchor` hangs from: the one the screen it was asked
 * on is showing, else the newest thread of that repository (or review). It is a
 * person, not a program, who gets the reason when there is none.
 */
async function parentThread(api: ApiClient, anchor: CodeAnchor): Promise<string> {
  const reviewId = anchor.reviewId ?? null;
  const shown = await surfaceFor(anchor.root, reviewId)?.threadId();
  if (shown) return shown;
  const conversations = await fetchConversationList({ spaceId: null, filterMode: 'all', searchQuery: '' }, api);
  const newest = conversations
    .filter((conversation) =>
      reviewId ? conversation.reviewId === reviewId : conversation.explorerRoot === anchor.root && !conversation.reviewId)
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt))[0];
  if (newest) return newest.id;
  throw new Error(reviewId
    ? 'Open the chat beside this review once, then ask again.'
    : 'Open the chat beside this folder once, then ask again.');
}

/** What the caches hold about a tangent just made, so the screen shows it before any list is read again. */
function recordTangent(queryClient: QueryClient, dto: Wire.ConversationTangentDto, tangent: CodeTangent): void {
  const parentKey = conversationKeys.tangents(dto.parentConversationId);
  if (queryClient.getQueryData<Wire.ConversationTangentDto[]>(parentKey)) {
    queryClient.setQueryData<Wire.ConversationTangentDto[]>(parentKey, (current) => [dto, ...(current ?? [])]);
  } else {
    void queryClient.invalidateQueries({ queryKey: parentKey });
  }
  const fileKey = codeTangentKeys.file(tangent.anchor.root, tangent.anchor.path);
  if (queryClient.getQueryData<CodeTangent[]>(fileKey)) {
    queryClient.setQueryData<CodeTangent[]>(fileKey, (current) =>
      [...(current ?? []), tangent].sort((a, b) => a.anchor.startLine - b.anchor.startLine));
  } else {
    void queryClient.invalidateQueries({ queryKey: fileKey });
  }
  // The counts are rows per file and version, not a list to put the tangent in.
  void queryClient.invalidateQueries({ queryKey: codeTangentKeys.summaries(tangent.anchor.root) });
}

/**
 * Starts a tangent on `anchor`, hanging from the chat of the screen it is
 * asked on, and, with a `question`, asks it there. Resolves once the tangent
 * exists; its answer arrives in its conversation.
 */
export function useAskCodeTangent(): { ask: (anchor: CodeAnchor, question?: string) => Promise<CodeTangent>; asking: boolean } {
  const api = useApi();
  const queryClient = useQueryClient();
  const sendMessage = useConversationsStore((state) => state.sendMessage);
  const mutation = useMutation({
    mutationFn: async ({ anchor, question }: { anchor: CodeAnchor; question?: string }): Promise<CodeTangent> => {
      const parentConversationId = await parentThread(api, anchor);
      const dto = unwrapApiResult(await api.createCodeTangent({ parentConversationId, anchor: toWireAnchor(anchor) }));
      const tangent = toCodeTangent(dto);
      if (!tangent) throw new Error('The tangent was made but has no anchored lines.');
      recordTangent(queryClient, dto, tangent);
      const asked = question?.trim();
      if (asked) void sendMessage(asked, tangent.id);
      return tangent;
    },
  });
  const { mutateAsync } = mutation;
  return {
    ask: (anchor, question) => mutateAsync({ anchor, question }),
    asking: mutation.isPending,
  };
}
