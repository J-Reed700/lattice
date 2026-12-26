import { useMutation, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { CORPUS_SHAPE_QUERY_KEY } from '@/features/corpus-shape/hooks/useCorpusShapeQuery';
import { LIBRARY_DOCUMENTS_QUERY_KEY } from '@/features/files/hooks/useLibraryDocumentsQuery';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { corpusKeys } from '@/shared/queryKeys/corpusKeys';
import { dashboardKeys } from '@/shared/queryKeys/dashboardKeys';

export interface IngestWebSourceArgs {
  url: string;
  spaceId?: string;
  /** Leave the linked documents alone; a batch reloads them once at its end. */
  skipRefresh?: boolean;
}

/**
 * Files a conversation's attachments into the library and indexes its web
 * sources. Each answers with the command's result so the view can say why it
 * failed; a success reloads the conversation's linked documents first.
 */
export function useConversationSourceFiling(conversationId: string) {
  const api = useApi();
  const queryClient = useQueryClient();
  const loadLinkedDocuments = useConversationsStore((state) => state.loadConversationLinkedDocuments);
  const invalidateLibraryViews = () =>
    Promise.all([
      queryClient.invalidateQueries({ queryKey: LIBRARY_DOCUMENTS_QUERY_KEY }),
      queryClient.invalidateQueries({ queryKey: dashboardKeys.all }),
      queryClient.invalidateQueries({ queryKey: CORPUS_SHAPE_QUERY_KEY }),
      queryClient.invalidateQueries({ queryKey: corpusKeys.all }),
      queryClient.invalidateQueries({ queryKey: ['spaces', 'documents'] }),
      queryClient.invalidateQueries({ queryKey: ['search'] }),
    ]);
  const addToLibrary = useMutation({
    mutationFn: (documentIds: string[]) => api.addDocumentsToLibrary(documentIds),
    onSuccess: async (result) => {
      if (!result.ok) return;
      await Promise.all([loadLinkedDocuments(conversationId), invalidateLibraryViews()]);
    },
  });
  const ingestWebSource = useMutation({
    mutationFn: ({ url, spaceId }: IngestWebSourceArgs) =>
      api.ingestWebUrl(url, { conversationId, spaceId }),
    onSuccess: async (result, { skipRefresh }) => {
      if (!result.ok) return;
      await Promise.all([
        ...(!skipRefresh ? [loadLinkedDocuments(conversationId)] : []),
        invalidateLibraryViews(),
      ]);
    },
  });
  return {
    addDocumentsToLibrary: addToLibrary.mutateAsync,
    ingestWebSource: ingestWebSource.mutateAsync,
  };
}
