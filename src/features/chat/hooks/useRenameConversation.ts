import { useCallback, useContext } from 'react';

import { QueryClientContext } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useOptionalConversationsStore } from '@/shared/conversations/conversationsStore';
import { patchRenamedConversationCaches } from '@/shared/conversations/renameCaches';
import { toast } from '@/stores/toastStore';

/**
 * Renames any conversation or tangent and updates every cached list, detail,
 * and tangent query holding its title. Uses the root conversations store when
 * mounted inside `ConversationsProvider`, and falls back to the API client
 * directly when rendered standalone.
 */
export function useRenameConversation(): (id: string, title: string) => Promise<boolean> {
  const api = useApi();
  const queryClient = useContext(QueryClientContext);
  const storeRename = useOptionalConversationsStore((state) => state.renameConversation);

  return useCallback(
    async (id: string, title: string): Promise<boolean> => {
      const nextTitle = title.trim();
      if (!nextTitle) return false;
      if (storeRename) {
        const renamed = await storeRename(id, nextTitle);
        if (!renamed) {
          const uiState = conversationUiStore.getState();
          const reason = uiState.scopedErrors.get(id) ?? uiState.error;
          if (reason) toast.error("Couldn't rename", { message: reason });
        }
        return renamed;
      }
      const result = await api.renameConversation(id, nextTitle);
      if (!result.ok) {
        toast.error("Couldn't rename", { message: result.error });
        return false;
      }
      if (queryClient) {
        patchRenamedConversationCaches(queryClient, id, nextTitle);
        await queryClient.invalidateQueries({ queryKey: conversationKeys.allBookmarks });
      }
      return true;
    },
    [api, queryClient, storeRename],
  );
}
