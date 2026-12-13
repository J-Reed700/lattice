import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { DOWNLOADED_MODELS_QUERY_KEY } from '@/features/model/hooks/useDownloadedModels';
import { LOADED_MODELS_QUERY_KEY } from '@/features/model/hooks/useLoadedModels';
import { VaultAPI, type ApiClient } from '@/lib/api';
import type { LocalAiDiagnostics } from '@/lib/bindings';
import { ACTIVE_MODELS_QUERY_KEY } from '@/lib/queryClient';

export const LOCAL_AI_DIAGNOSTICS_QUERY_KEY = ['health', 'local-ai-diagnostics'] as const;

async function fetchLocalAiDiagnostics(
  api: ApiClient = VaultAPI,
): Promise<LocalAiDiagnostics | null> {
  if (typeof api.getLocalAiDiagnostics !== 'function') {
    return null;
  }
  const result = await api.getLocalAiDiagnostics();
  if (!result.ok) {
    throw new Error(result.error);
  }
  return result.data;
}

async function runReconnectLocalAi(api: ApiClient = VaultAPI): Promise<LocalAiDiagnostics> {
  const result = await api.reconnectLocalAi();
  if (!result.ok) {
    throw new Error(result.error);
  }
  return result.data;
}

export function useLocalAiDiagnostics() {
  const api = useApi();
  const queryClient = useQueryClient();

  const query = useQuery({
    queryKey: LOCAL_AI_DIAGNOSTICS_QUERY_KEY,
    queryFn: () => fetchLocalAiDiagnostics(api),
    staleTime: 15_000,
    refetchOnWindowFocus: false,
  });

  const reconnectMutation = useMutation({
    mutationFn: () => runReconnectLocalAi(api),
    onSuccess: async (freshReport) => {
      queryClient.setQueryData(LOCAL_AI_DIAGNOSTICS_QUERY_KEY, freshReport);
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: DOWNLOADED_MODELS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: ACTIVE_MODELS_QUERY_KEY }),
        queryClient.invalidateQueries({ queryKey: LOADED_MODELS_QUERY_KEY }),
      ]);
    },
  });

  return {
    report: query.data ?? null,
    isLoading: query.isLoading,
    isFetching: query.isFetching,
    error: query.error instanceof Error ? query.error.message : null,
    recheck: () => query.refetch(),
    reconnect: () => reconnectMutation.mutateAsync(),
    isReconnecting: reconnectMutation.isPending,
    reconnectError:
      reconnectMutation.error instanceof Error ? reconnectMutation.error.message : null,
  };
}
