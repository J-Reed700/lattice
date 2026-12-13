import { useCallback, useMemo, useRef } from 'react';

import { useApi } from '@/contexts/ApiContext';
import { useBoundThread } from '@/features/chat';
import { bindThreadToFolder, useExplorerFolderMutations, useExplorerFoldersQuery } from '@/features/explorer/api/queries';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { Conversation } from '@/types/conversation';

/** Under the list prefix, so every list invalidation refreshes it too. */
const threadsKey = (root: string) => [...conversationKeys.lists, 'explorer', root] as const;

export interface ExplorerThreads {
  threads: Conversation[];
  activeId: string | null;
  /** True while the thread for this folder is being found or made. */
  preparing: boolean;
  error: string | null;
  select: (_id: string) => void;
  create: () => Promise<void>;
  rename: (_id: string, _title: string) => Promise<boolean>;
  remove: (_id: string) => Promise<boolean>;
  retry: () => void;
}

/**
 * The conversations bound to a folder, and which of them the chat shows.
 *
 * Keeps the active folder thread in local state (projected into `<ChatPanel />`
 * via `ScopedConversationProvider`) so visiting Explorer never overwrites
 * `/chat`'s `activeConversationId`.
 */
export function useExplorerThread(root: string | null, rootName: string): ExplorerThreads {
  const api = useApi();
  const foldersQuery = useExplorerFoldersQuery();
  const lastThreadId = foldersQuery.data?.folders.find((folder) => folder.root === root)?.lastThreadId ?? null;
  const { mutate: saveLastThread } = useExplorerFolderMutations().setLastThread;
  /** The last thread written per folder, so a write is not repeated while the list refreshes. */
  const writtenRef = useRef<Record<string, string>>({});

  const rememberThread = useCallback(
    (folder: string, conversationId: string) => {
      if (lastThreadId === conversationId || writtenRef.current[folder] === conversationId) return;
      writtenRef.current[folder] = conversationId;
      // Best effort: losing it only means the folder reopens on its newest thread.
      saveLastThread(
        { root: folder, conversationId },
        {
          onError: () => {
            if (writtenRef.current[folder] === conversationId) delete writtenRef.current[folder];
          },
        },
      );
    },
    [lastThreadId, saveLastThread],
  );

  const queryKey = useMemo(() => threadsKey(root ?? ''), [root]);
  const filter = useCallback(
    // A review's chat is bound to the folder too, for its index; it lives in the review.
    (conversation: Conversation) => conversation.explorerRoot === root && !conversation.reviewId,
    [root],
  );
  const bind = useCallback(
    async (conversationId: string, folder: string) => {
      const bound = await bindThreadToFolder(conversationId, folder, api);
      if (!bound.ok) throw new Error(bound.error);
    },
    [api],
  );
  const patchDetail = useCallback(
    (conversation: Conversation, folder: string): Conversation => ({ ...conversation, explorerRoot: folder }),
    [],
  );

  const bound = useBoundThread({
    scopeKey: root,
    queryKey,
    filter,
    titlePrefix: rootName,
    autoCreate: true,
    waitingForDependency: foldersQuery.isPending,
    preferredId: lastThreadId,
    bind,
    patchDetail,
    onThreadActive: rememberThread,
  });

  const { create: createBound } = bound;
  const create = useCallback(async () => {
    await createBound();
  }, [createBound]);

  return {
    threads: bound.threads,
    activeId: bound.activeId,
    preparing: bound.preparing,
    error: bound.error,
    select: bound.select,
    create,
    rename: bound.rename,
    remove: bound.remove,
    retry: bound.retry,
  };
}
