/**
 * ModelRolesContext
 *
 * Single source of truth for role assignment state in the AI Models tab.
 * Every card in the grid (local cards + the Ollama meta-card) reads from
 * this context and calls `assignRole()` to mutate; llama.cpp and cloud
 * connections, which have no model row, call `assignUtilityReference()`.
 *
 * The utility model is either a row flag (a downloaded model or the Ollama
 * connection) or a reference in Settings (llama.cpp or a cloud model). The
 * reference wins on the Rust side, and each write here clears the other, so
 * only one is ever set.
 *
 * Why a context: chat/utility/embedding/learning assignments are shared state that
 * multiple sibling cards need to read. Prop-drilling from the tab root gets
 * messy; a context keeps the cards decoupled and the mutation path unified.
 */

import { createContext, useCallback, useContext, useMemo } from 'react';
import type { ReactNode } from 'react';

import { useActiveModels } from '@/features/model/hooks/useActiveModels';
import { useDownloadedModels } from '@/features/model/hooks/useDownloadedModels';
import type { ActiveModels, ModelRef } from '@/lib/bindings';
import type { RoleId } from '@/shared/settings/roleConfig';
import { useSettingsQuery, useUpdateSettingsMutation } from '@/shared/settings/useSettingsQuery';
import { toast } from '@/stores/toastStore';
import type { LLMSettings } from '@/types/api/settings';
import type { DownloadedModel } from '@/types/downloadedModels';
import { modelRefForRow } from '@/utils/chatModelSelection';

interface ModelRolesContextValue {
  models: DownloadedModel[];
  localModels: DownloadedModel[];
  ollamaModels: DownloadedModel[];
  chatProvider: LLMSettings['provider'] | undefined;
  /** The saved LLM settings; Chat and Learning read their state from them. */
  llmSettings: LLMSettings | undefined;
  /** What a chat on the Settings default and utility work run on now. */
  activeModels: ActiveModels | null;
  /** They could not be read, so nothing says what Chat and Utility resolve to. */
  activeModelsFailed: boolean;
  isLoading: boolean;
  /** The model list has been re-read since this page opened. */
  modelsFetchedAfterMount: boolean;
  /** Why the last refresh failed; null once one succeeds. */
  error: string | null;
  /** Refresh the model list from the backend. */
  refresh: () => Promise<void>;
  /** Assign `modelId` to the given role, or clear the role if modelId is null. */
  assignRole: (modelId: string | null, role: RoleId) => Promise<void>;
  /** Make a connection with no model row the utility model, or clear it with null. */
  assignUtilityReference: (modelRef: ModelRef | null) => Promise<void>;
}

const ModelRolesContext = createContext<ModelRolesContextValue | null>(null);

export function useModelRoles(): ModelRolesContextValue {
  const ctx = useContext(ModelRolesContext);
  if (!ctx) {
    throw new Error('useModelRoles must be used inside <ModelRolesProvider>');
  }
  return ctx;
}

interface ProviderProps {
  children: ReactNode;
}

const EMPTY_MODELS: DownloadedModel[] = [];

export function ModelRolesProvider({ children }: ProviderProps) {
  const { data: settings } = useSettingsQuery();
  const { mutateAsync: updateSettings } = useUpdateSettingsMutation();
  const llmSettings = settings?.llm;
  const chatProvider = llmSettings?.provider;
  const { activeModels, error: activeModelsError } = useActiveModels();
  const activeModelsFailed = activeModels === null && activeModelsError !== null;
  const {
    downloadedModels: models = EMPTY_MODELS,
    isLoading = false,
    isFetchedAfterMount: modelsFetchedAfterMount = false,
    error = null,
    fetchDownloadedModels,
    setActiveChatModel,
    setActiveEmbeddingModel,
    setActiveUtilityModel,
    clearActiveChatModel,
    clearActiveEmbeddingModel,
    clearActiveUtilityModel,
  } = useDownloadedModels({ refetchOnMount: 'always' });

  const refresh = useCallback(async () => {
    try {
      await fetchDownloadedModels();
    } catch {
      // React Query records the failure on `useDownloadedModels().error`.
    }
  }, [fetchDownloadedModels]);

  const assignRole = useCallback(
    async (modelId: string | null, role: RoleId) => {
      try {
        if (role === 'chat') {
          if (!chatProvider) throw new Error('Chat settings have not loaded. Please try again.');
          if (modelId === null) {
            await clearActiveChatModel();
            // An explicit Ollama provider keeps working even without a model
            // row assignment. Deselecting it must also stop that provider.
            if (chatProvider === 'ollama') {
              await updateSettings({ category: 'llm', updates: { provider: 'local' } });
            }
          } else {
            const model = models.find(candidate => candidate.model_id === modelId);
            if (!model) throw new Error('Model is no longer available. Please refresh and try again.');
            await setActiveChatModel(modelId);
            const provider = model.backend === 'ollama' ? 'ollama' : 'local';
            // Setting a row flag alone cannot override an explicit remote
            // provider. Persist the user's choice through both selection paths.
            if (chatProvider !== provider) {
              await updateSettings({ category: 'llm', updates: { provider } });
            }
          }
        } else if (role === 'embedding') {
          if (modelId === null) {
            await clearActiveEmbeddingModel();
          } else {
            await setActiveEmbeddingModel(modelId);
            toast.success('Embedding model activated');
          }
        } else if (role === 'utility') {
          if (modelId === null) {
            await clearActiveUtilityModel();
          } else {
            await setActiveUtilityModel(modelId);
          }
          if (llmSettings?.utilityModel) {
            await updateSettings({ category: 'llm', updates: { utilityModel: null } });
          }
        } else if (role === 'learning' || role === 'verifier') {
          // A reference in Settings, not a row flag: it can name an Ollama
          // tag as well as a file, and nothing else ever writes it.
          let modelRef = null;
          if (modelId !== null) {
            const model = models.find(candidate => candidate.model_id === modelId);
            if (!model) throw new Error('Model is no longer available. Please refresh and try again.');
            modelRef = modelRefForRow(model, llmSettings);
            if (!modelRef) throw new Error('Set the Ollama chat tag in Chat settings first.');
          }
          const key = role === 'learning' ? 'learningModel' : 'verifierModel';
          await updateSettings({ category: 'llm', updates: { [key]: modelRef } });
        }
      } catch (error) {
        toast.error(`Failed to set ${role} role`, {
          message: error instanceof Error ? error.message : String(error),
        });
      } finally {
        // A provider write can fail after the model assignment succeeded.
        // Always re-read the persisted assignments, including that case.
        await refresh();
      }
    },
    [
      setActiveChatModel,
      setActiveEmbeddingModel,
      setActiveUtilityModel,
      clearActiveChatModel,
      clearActiveEmbeddingModel,
      clearActiveUtilityModel,
      refresh,
      chatProvider,
      llmSettings,
      models,
      updateSettings,
    ],
  );

  const assignUtilityReference = useCallback(
    async (modelRef: ModelRef | null) => {
      try {
        // The reference first: it wins over a row flag, so the choice holds
        // even if clearing the row's flag then fails.
        await updateSettings({ category: 'llm', updates: { utilityModel: modelRef } });
        if (modelRef) await clearActiveUtilityModel();
      } catch (error) {
        toast.error('Failed to set utility role', {
          message: error instanceof Error ? error.message : String(error),
        });
      } finally {
        await refresh();
      }
    },
    [clearActiveUtilityModel, refresh, updateSettings],
  );

  const value = useMemo<ModelRolesContextValue>(() => {
    const localModels = models.filter((m) => (m.backend ?? 'local') === 'local');
    const ollamaModels = models.filter((m) => m.backend === 'ollama');
    return {
      models,
      localModels,
      ollamaModels,
      chatProvider,
      llmSettings,
      activeModels,
      activeModelsFailed,
      isLoading,
      modelsFetchedAfterMount,
      error,
      refresh,
      assignRole,
      assignUtilityReference,
    };
  }, [models, chatProvider, llmSettings, activeModels, activeModelsFailed, isLoading, modelsFetchedAfterMount, error, refresh, assignRole, assignUtilityReference]);

  return <ModelRolesContext.Provider value={value}>{children}</ModelRolesContext.Provider>;
}
