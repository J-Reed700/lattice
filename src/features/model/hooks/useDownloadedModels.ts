import { useCallback, useEffect, useMemo } from 'react';

import { queryOptions, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type UnlistenFn } from '@tauri-apps/api/event';

import { useApi } from '@/contexts/ApiContext';
import { LEARNING_COURSE_INDEX_ROOT } from '@/features/learning/api/learningQueryKeys';
import { DOWNLOADS_QUERY_KEY } from '@/features/model/hooks/useDownloads';
import { LOADED_MODELS_QUERY_KEY } from '@/features/model/hooks/useLoadedModels';
import { SPEECH_STATUS_QUERY_KEY } from '@/features/speech/hooks/useSpeech';
import { TRANSCRIPTION_STATUS_QUERY_KEY } from '@/features/transcription/hooks/useTranscriptionStatus';
import { VaultAPI, type ApiClient } from '@/lib/api';
import { ACTIVE_MODELS_QUERY_KEY, SETTINGS_QUERY_KEY } from '@/lib/queryClient';
import { toast } from '@/stores/toastStore';
import type { ApiResult } from '@/types';
import type { DownloadedModel } from '@/types/downloadedModels';
import { TauriEventNames, EventSchemas, listenValidated } from '@/types/events';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

export const DOWNLOADED_MODELS_QUERY_KEY = ['downloaded-models'] as const;

/** Surface the backend's specific reason (`details.details`) when `ApiError.message` is only a generic category. */
function apiErrorMessage(result: { error: string; details?: { details?: unknown } }): string {
  const detail = result.details?.details;
  return typeof detail === 'string' && detail.trim().length > 0 ? detail : result.error;
}

async function loadDownloadedModels(api: ApiClient = VaultAPI): Promise<DownloadedModel[]> {
  const result = await api.getDownloadedModels();
  if (!result.ok) throw new Error(apiErrorMessage(result));
  return result.data;
}

export const downloadedModelsQueryOptions = (api: ApiClient = VaultAPI) =>
  queryOptions<DownloadedModel[]>({
    queryKey: DOWNLOADED_MODELS_QUERY_KEY,
    queryFn: () => loadDownloadedModels(api),
    staleTime: 30_000,
  });

/**
 * `refetchOnMount: 'always'` lets a settings page insist on a fresh list: a
 * projector or reranker finishing sends no event that refreshes it.
 */
export const useDownloadedModels = (options: { refetchOnMount?: 'always' } = {}) => {
  const api = useApi();
  const queryClient = useQueryClient();
  const modelsQuery = useQuery({ ...downloadedModelsQueryOptions(api), refetchOnMount: options.refetchOnMount });
  const downloadedModels = useMemo(() => modelsQuery.data ?? [], [modelsQuery.data]);
  const activeEmbeddingModel = useMemo(
    () => downloadedModels.find((model) => model.is_active_for_embedding) ?? null,
    [downloadedModels]
  );
  const downloadedModelMap = useMemo(
    () => new Map(downloadedModels.map((model) => [model.id, model])),
    [downloadedModels]
  );

  const refresh = useCallback(async (): Promise<DownloadedModel[]> =>
    queryClient.fetchQuery({
      queryKey: DOWNLOADED_MODELS_QUERY_KEY,
      queryFn: () => loadDownloadedModels(api),
      staleTime: 0,
    }), [api, queryClient]);

  const invalidateModels = useCallback(async () => {
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: DOWNLOADED_MODELS_QUERY_KEY }),
      queryClient.invalidateQueries({ queryKey: SETTINGS_QUERY_KEY }),
      queryClient.invalidateQueries({ queryKey: ACTIVE_MODELS_QUERY_KEY }),
    ]);
  }, [queryClient]);

  const invalidateModelsAndCourseIndex = useCallback(async () => {
    await Promise.all([
      invalidateModels(),
      queryClient.invalidateQueries({ queryKey: LEARNING_COURSE_INDEX_ROOT }),
    ]);
  }, [invalidateModels, queryClient]);

  const setActiveChatMutation = useMutation({
    mutationFn: async (modelId: string) => {
      const result = await api.setActiveChatModel(modelId);
      if (!result.ok) throw new Error(apiErrorMessage(result));
    },
    onSuccess: invalidateModels,
  });
  const setActiveEmbeddingMutation = useMutation({
    mutationFn: async (modelId: string) => {
      const result = await api.setActiveEmbeddingModel(modelId);
      if (!result.ok) throw new Error(apiErrorMessage(result));
    },
    onSuccess: invalidateModelsAndCourseIndex,
  });
  const setActiveUtilityMutation = useMutation({
    mutationFn: async (modelId: string) => {
      const result = await api.setActiveUtilityModel(modelId);
      if (!result.ok) throw new Error(apiErrorMessage(result));
    },
    onSuccess: invalidateModels,
  });
  const clearActiveChatMutation = useMutation({
    mutationFn: async () => {
      const result = await api.clearActiveChatModel();
      if (!result.ok) throw new Error(apiErrorMessage(result));
    },
    onSuccess: invalidateModels,
  });
  const clearActiveEmbeddingMutation = useMutation({
    mutationFn: async () => {
      const result = await api.clearActiveEmbeddingModel();
      if (!result.ok) throw new Error(apiErrorMessage(result));
    },
    onSuccess: invalidateModelsAndCourseIndex,
  });
  const clearActiveUtilityMutation = useMutation({
    mutationFn: async () => {
      const result = await api.clearActiveUtilityModel();
      if (!result.ok) throw new Error(apiErrorMessage(result));
    },
    onSuccess: invalidateModels,
  });
  const deleteModelMutation = useMutation({
    mutationFn: async ({ id, deleteFile }: { id: string; deleteFile: boolean }) => {
      const result = await api.deleteDownloadedModel(id, deleteFile);
      if (!result.ok) throw new Error(apiErrorMessage(result));
    },
    onSuccess: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: DOWNLOADS_QUERY_KEY }),
        invalidateModelsAndCourseIndex(),
      ]);
    },
  });

  const isModelDownloaded = useCallback(async (modelId: string): Promise<boolean> => {
    const result = await api.isModelDownloaded(modelId);
    if (result.ok) return result.data;
    return downloadedModels.some((model) => model.model_id === modelId);
  }, [api, downloadedModels]);

  // A warm-up loads a model, maybe on the CPU: the loaded list says which.
  const warmUp = useCallback(async (call: () => Promise<ApiResult<null>>) => {
    const result = await call();
    await queryClient.invalidateQueries({ queryKey: LOADED_MODELS_QUERY_KEY });
    if (!result.ok) throw new Error(apiErrorMessage(result));
  }, [queryClient]);
  const warmUpActiveChatModel = useCallback(() => warmUp(api.warmUpActiveChatModel), [api.warmUpActiveChatModel, warmUp]);
  const warmUpActiveUtilityModel = useCallback(() => warmUp(api.warmUpActiveUtilityModel), [api.warmUpActiveUtilityModel, warmUp]);
  /** Loads the Learning model set in Settings; a failure changes no setting. */
  const warmUpLearningModel = useCallback(() => warmUp(api.warmUpLearningModel), [api.warmUpLearningModel, warmUp]);
  const unloadLocalModel = useCallback(async (modelId: string): Promise<boolean> => {
    const result = await api.unloadLocalModel(modelId);
    await queryClient.invalidateQueries({ queryKey: LOADED_MODELS_QUERY_KEY });
    if (!result.ok) throw new Error(apiErrorMessage(result));
    return result.data;
  }, [api, queryClient]);

  return {
    downloadedModels,
    downloadedModelMap,
    activeEmbeddingModel,
    isLoading: modelsQuery.isLoading,
    isFetchedAfterMount: modelsQuery.isFetchedAfterMount,
    error: modelsQuery.error?.message ?? null,
    fetchDownloadedModels: refresh,
    isModelDownloaded,
    setActiveChatModel: setActiveChatMutation.mutateAsync,
    warmUpActiveChatModel,
    warmUpActiveUtilityModel,
    warmUpLearningModel,
    unloadLocalModel,
    setActiveEmbeddingModel: setActiveEmbeddingMutation.mutateAsync,
    setActiveUtilityModel: setActiveUtilityMutation.mutateAsync,
    clearActiveChatModel: clearActiveChatMutation.mutateAsync,
    clearActiveEmbeddingModel: clearActiveEmbeddingMutation.mutateAsync,
    clearActiveUtilityModel: clearActiveUtilityMutation.mutateAsync,
    deleteDownloadedModel: (id: string, deleteFile = true) =>
      deleteModelMutation.mutateAsync({ id, deleteFile }),
    getActiveModel: async () => (await refresh()).find((model) => model.is_active_for_chat) ?? null,
    getActiveEmbeddingModel: async () =>
      (await refresh()).find((model) => model.is_active_for_embedding) ?? null,
    getDownloadedModel: (id: string) => downloadedModels.find((model) => model.id === id),
    getAllDownloadedModels: () => downloadedModels,
  };
};

/** Own the model-completion listener at one app-level mount. */
export function reportWarmupFailure(
  result: ApiResult<null>,
  modelName: string,
  role: 'chat' | 'utility'
): void {
  if (result.ok) return;
  const reason = apiErrorMessage(result);
  console.warn(`[useDownloadedModels] post-download ${role} warmup failed:`, reason);
  toast.error(`${modelName} downloaded but couldn't start`, {
    message: `The ${role} model failed to load: ${reason}`,
  });
}

export const useDownloadedModelsListener = () => {
  const api = useApi();
  const queryClient = useQueryClient();
  const { fetchDownloadedModels } = useDownloadedModels();

  useEffect(() => {
    let isMounted = true;
    let unlistenFn: UnlistenFn | undefined;

    void (async () => {
      try {
        const listener = await listenValidated(
          TauriEventNames.Downloads.Completed,
          EventSchemas.Downloads.Completed,
          handleAsyncEvent(async (event) => {
            const { modelName } = event.payload;
            try {
              const updated = await fetchDownloadedModels();
              await Promise.all([
                queryClient.invalidateQueries({ queryKey: SETTINGS_QUERY_KEY }),
                queryClient.invalidateQueries({ queryKey: SPEECH_STATUS_QUERY_KEY }),
                queryClient.invalidateQueries({ queryKey: TRANSCRIPTION_STATUS_QUERY_KEY }),
              ]);
              toast.success(`${modelName} ready`);
              const completed = updated.find((model) => model.model_name === modelName);
              // Warm-up answers with an ApiResult and never rejects, so the
              // failure is in `ok`, not in a catch.
              if (completed?.is_active_for_chat) {
                void api.warmUpActiveChatModel().then((result) =>
                  reportWarmupFailure(result, modelName, 'chat')
                );
              }
              if (completed?.is_active_for_utility) {
                void api.warmUpActiveUtilityModel().then((result) =>
                  reportWarmupFailure(result, modelName, 'utility')
                );
              }
            } catch (error) {
              console.error('[useDownloadedModels] Failed to refresh after completion:', error);
            }
          }),
          (error) => console.error('[useDownloadedModels] Invalid completion event:', error.format())
        );
        if (!isMounted) listener();
        else unlistenFn = listener;
      } catch (error) {
        console.error('[useDownloadedModels] Failed to setup event listener:', error);
      }
    })();

    void fetchDownloadedModels().catch(() => {
      // Expected during first run when no local model exists yet.
    });
    return () => {
      isMounted = false;
      unlistenFn?.();
    };
  }, [api, fetchDownloadedModels, queryClient]);
};
