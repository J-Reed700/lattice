import { useCallback, useEffect } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { type UnlistenFn } from '@tauri-apps/api/event';

import { useApi } from '@/contexts/ApiContext';
import { SETTINGS_QUERY_KEY } from '@/features/settings/hooks/useSettingsQuery';
import { VaultAPI, type ApiClient } from '@/lib/api';
import { toast } from '@/stores/toastStore';
import type { ApiResult } from '@/types';
import type { DownloadedModel } from '@/types/downloadedModels';
import { TauriEventNames, EventSchemas, formatValidationError, listenValidated } from '@/types/events';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

export const DOWNLOADED_MODELS_QUERY_KEY = ['downloaded-models'] as const;

/** Surface the backend's specific reason (`details.details`) when `ApiError.message` is only a generic category. */
export function downloadedModelErrorMessage(result: { error: string; details?: { details?: unknown } }): string {
  const detail = result.details?.details;
  return typeof detail === 'string' && detail.trim().length > 0 ? detail : result.error;
}

export async function loadDownloadedModels(api: ApiClient = VaultAPI): Promise<DownloadedModel[]> {
  const result = await api.getDownloadedModels();
  if (!result.ok) throw new Error(downloadedModelErrorMessage(result));
  return result.data;
}

/** Own the model-completion listener at one app-level mount. */
export function reportWarmupFailure(
  result: ApiResult<null>,
  modelName: string,
  role: 'chat' | 'utility'
): void {
  if (result.ok) return;
  const reason = downloadedModelErrorMessage(result);
  console.warn(`[useDownloadedModels] post-download ${role} warmup failed:`, reason);
  toast.error(`${modelName} downloaded but couldn't start`, {
    message: `The ${role} model failed to load: ${reason}`,
  });
}

export const useDownloadedModelsListener = () => {
  const api = useApi();
  const queryClient = useQueryClient();

  const fetchDownloadedModels = useCallback(
    async (): Promise<DownloadedModel[]> =>
      queryClient.fetchQuery({
        queryKey: DOWNLOADED_MODELS_QUERY_KEY,
        queryFn: () => loadDownloadedModels(api),
        staleTime: 0,
      }),
    [api, queryClient],
  );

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
              await queryClient.invalidateQueries({ queryKey: SETTINGS_QUERY_KEY });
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
          (error) => console.error('[useDownloadedModels] Invalid completion event:', formatValidationError(error))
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
