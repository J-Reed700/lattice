import { useCallback, useContext } from 'react';

import { QueryClientContext } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { LIBRARY_DOCUMENTS_QUERY_KEY } from '@/features/files/hooks/useLibraryDocumentsQuery';
import { corpusKeys } from '@/shared/queryKeys/corpusKeys';
import { dashboardKeys } from '@/shared/queryKeys/dashboardKeys';

/** Rename a document's display name; the file on disk keeps its own. */
export function useRenameDocument() {
  const api = useApi();
  const queryClient = useContext(QueryClientContext);
  return useCallback(
    async (documentId: string, name: string) => {
      const result = await api.renameDocument(documentId, name);
      if (result.ok && queryClient) {
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: LIBRARY_DOCUMENTS_QUERY_KEY }),
          queryClient.invalidateQueries({ queryKey: corpusKeys.all }),
          queryClient.invalidateQueries({ queryKey: dashboardKeys.all }),
          queryClient.invalidateQueries({ queryKey: ['neighborhood'] }),
          queryClient.invalidateQueries({ queryKey: ['spaces', 'documents'] }),
          queryClient.invalidateQueries({ queryKey: ['search'] }),
        ]);
      }
      return result;
    },
    [api, queryClient],
  );
}
