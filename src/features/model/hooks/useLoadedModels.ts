import { useQuery } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { VaultAPI, type ApiClient } from '@/lib/api';
import type { LoadedModelDto, ModelRef } from '@/lib/bindings';
import { sameModelRef } from '@/utils/chatModelSelection';

/**
 * The models loaded right now. Invalidated when a turn pins its model, which
 * is when a model may just have loaded, or loaded on the CPU, and when a role
 * finishes warming up (useModelWarmupListener).
 */
export const LOADED_MODELS_QUERY_KEY = ['loaded-models'] as const;

/**
 * How often the list is read again while a model in it runs on the CPU. An
 * unloaded or evicted model announces nothing, and its "on CPU" must not
 * outlive it.
 */
export const DEGRADED_RECHECK_MS = 15_000;

async function loadLoadedModels(api: ApiClient = VaultAPI): Promise<LoadedModelDto[]> {
  const result = await api.listLoadedModels();
  if (!result.ok) throw new Error(result.error);
  return result.data;
}

export function useLoadedModels() {
  const api = useApi();
  const query = useQuery<LoadedModelDto[]>({
    queryKey: LOADED_MODELS_QUERY_KEY,
    queryFn: () => loadLoadedModels(api),
    staleTime: 15_000,
    refetchInterval: (query) =>
      query.state.data?.some((entry) => entry.model.kind === 'local' || entry.degraded)
        ? DEGRADED_RECHECK_MS
        : false,
  });
  return query.data ?? EMPTY;
}

const EMPTY: LoadedModelDto[] = [];

/**
 * The loaded local instance matching `modelId`, if any.
 */
export function loadedLocalModelFor(
  modelId: string,
  loaded: LoadedModelDto[],
): LoadedModelDto | null {
  return (
    loaded.find(
      (entry) => entry.model.kind === 'local' && entry.model.model_id === modelId,
    ) ?? null
  );
}

/**
 * Why `model` is running on the CPU, when a loaded instance of it is; `null`
 * when it is not loaded or runs on the GPU.
 */
export function degradedReasonFor(model: ModelRef | null | undefined, loaded: LoadedModelDto[]): string | null {
  if (!model) return null;
  return loaded.find((entry) => entry.degraded && sameModelRef(entry.model, model))?.degraded ?? null;
}
