import { useCallback, useContext } from 'react';

import { QueryClientContext } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { CORPUS_SHAPE_QUERY_KEY } from '@/features/corpus-shape/hooks/useCorpusShapeQuery';
import { dashboardKeys } from '@/features/dashboard/api/queryKeys';
import { LIBRARY_DOCUMENTS_QUERY_KEY } from '@/features/files/hooks/useLibraryDocumentsQuery';

/** Bringing a web page into the library: a look before, and the import. */
export function useWebImport() {
  const api = useApi();
  const queryClient = useContext(QueryClientContext);
  const preview = useCallback((url: string) => api.fetchUrlPreview(url), [api]);
  const importPage = useCallback(
    async (url: string) => {
      const result = await api.ingestWebUrl(url);
      if (result.ok && queryClient) {
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: LIBRARY_DOCUMENTS_QUERY_KEY }),
          queryClient.invalidateQueries({ queryKey: dashboardKeys.all }),
          queryClient.invalidateQueries({ queryKey: CORPUS_SHAPE_QUERY_KEY }),
          queryClient.invalidateQueries({ queryKey: ['spaces', 'documents'] }),
          queryClient.invalidateQueries({ queryKey: ['search'] }),
        ]);
      }
      return result;
    },
    [api, queryClient],
  );
  return { preview, importPage };
}
