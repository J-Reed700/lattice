/**
 * Catalog — browse & download models, manage model directories, and store a
 * Hugging Face token for gated downloads.
 */

import { useContext, useEffect, useMemo, useRef } from 'react';

import { QueryClientContext } from '@tanstack/react-query';
import { ArrowUpRight, Boxes, FolderPlus, X } from 'lucide-react';

import { Button, PageHeader, SettingsRow, SettingsSection } from '@/components/ui';
import { DOWNLOADED_MODELS_QUERY_KEY } from '@/features/model/hooks/useDownloadedModels';
import { useModelDownloadPath } from '@/features/model/hooks/useModelDownloadPath';
import { useModelCatalogStore } from '@/features/model/stores/modelCatalogStore';
import { useRegisterPaletteCommands } from '@/features/palette/hooks/useRegisterPaletteCommands';
import type { PaletteCommand } from '@/features/palette/stores/paletteCommandsStore';
import { usePickDirectoryDialog } from '@/features/settings/hooks/usePickDirectoryDialog';
import { toast } from '@/stores/toastStore';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { ROW_ACTION_CLASS } from './shared';
import { useLlmSettings } from './useLlmSettings';
import { HuggingFaceSettings } from '../HuggingFaceSettings';
import { ModelCatalogBrowser } from '../ModelCatalog';

export function ModelsTab() {
  const queryClient = useContext(QueryClientContext);
  const { llmSettings, saveLlmUpdates } = useLlmSettings();
  const { isPicking: isAddingExternalDirectory, pickDirectory } = usePickDirectoryDialog();

  const { modelDownloadPath, isLoadingModelDownloadPath, loadModelDownloadPath } =
    useModelDownloadPath();
  const selectedCatalogModel = useModelCatalogStore((state) => state.selectedModel);
  const catalogSectionRef = useRef<HTMLDivElement | null>(null);

  const externalModelDirectories = llmSettings?.externalModelDirectories ?? [];

  useEffect(() => {
    if (selectedCatalogModel && catalogSectionRef.current) {
      catalogSectionRef.current.scrollIntoView({
        block: 'start',
        behavior: 'smooth',
      });
    }
  }, [selectedCatalogModel]);

  const persistExternalDirectories = async (directories: string[]): Promise<boolean> => {
    if (!llmSettings) return false;

    const normalized = Array.from(
      new Set(directories.map((dir) => dir.trim()).filter((dir) => dir.length > 0)),
    );

    const saved = await saveLlmUpdates({
      externalModelDirectories: normalized,
    });
    if (saved) {
      void queryClient?.invalidateQueries({ queryKey: DOWNLOADED_MODELS_QUERY_KEY });
    }
    return saved;
  };

  const handleAddExternalDirectory = async () => {
    try {
      const selected = await pickDirectory('Select Model Folder');
      if (!selected) {
        return;
      }

      if (externalModelDirectories.includes(selected)) {
        toast.info('Folder already added');
        return;
      }

      const saved = await persistExternalDirectories([...externalModelDirectories, selected]);
      if (saved) {
        toast.success('External model folder added');
      }
    } catch (error) {
      toast.error("Couldn't add that folder", {
        message: String(error),
      });
    }
  };

  const handleRemoveExternalDirectory = async (path: string) => {
    await persistExternalDirectories(
      externalModelDirectories.filter((directory) => directory !== path),
    );
  };

  const paletteCommands = useMemo<PaletteCommand[]>(
    () => [
      {
        id: 'models.browseCatalog',
        label: 'Browse model catalog',
        group: 'Models',
        icon: Boxes,
        run: () => {
          catalogSectionRef.current?.scrollIntoView({ block: 'start', behavior: 'smooth' });
        },
      },
    ],
    [],
  );
  useRegisterPaletteCommands(paletteCommands);

  return (
    <>
      <PageHeader
        title="Catalog"
        description="Browse and download models to run on this computer."
        actions={
          <Button
            type="button"
            variant="outline"
            onClick={() =>
              window.dispatchEvent(
                new CustomEvent('settings:navigate-tab', {
                  detail: { tab: 'downloaded-models' },
                }),
              )
            }
          >
            Models &amp; Roles
            <ArrowUpRight className="ml-2 h-4 w-4" aria-hidden="true" />
          </Button>
        }
      />

      <div ref={catalogSectionRef}>
        <SettingsSection title="Browse models" className="model-catalog-section">
          <ModelCatalogBrowser
            routerModelId={llmSettings?.router?.model}
            onSetRouterModel={async (modelId) => {
              if (!llmSettings) return;
              await saveLlmUpdates({
                router: {
                  ...llmSettings.router,
                  model: modelId,
                },
              });
            }}
          />
        </SettingsSection>
      </div>

      <SettingsSection title="Model storage">
        <SettingsRow label="Downloads folder" stacked>
          {isLoadingModelDownloadPath ? (
            <p className="text-sm text-text-muted">Loading…</p>
          ) : modelDownloadPath ? (
            <p className="break-all font-mono text-xs text-text-primary">{modelDownloadPath}</p>
          ) : (
            <div className="flex items-center gap-2">
              <p className="text-sm text-text-muted">
                Couldn&apos;t read the models folder. Check that the app has disk access.
              </p>
              <button
                type="button"
                onClick={() => void loadModelDownloadPath()}
                className="shrink-0 text-sm text-text-secondary transition-colors duration-fast hover:text-text-primary"
              >
                Try again
              </button>
            </div>
          )}
        </SettingsRow>
      </SettingsSection>

      <SettingsSection
        title="External model folders"
        actions={
          <Button
            type="button"
            variant="outline"
            onClick={handleAsyncEvent(handleAddExternalDirectory)}
            disabled={isAddingExternalDirectory}
          >
            <FolderPlus className="mr-2 h-4 w-4" aria-hidden="true" />
            {isAddingExternalDirectory ? 'Adding…' : 'Add folder'}
          </Button>
        }
      >
        {externalModelDirectories.length === 0 ? (
          <div className="border-b border-border-subtle py-3 text-sm text-text-muted">
            Already have GGUF files on disk? Add a folder to make them available in Lattice.
          </div>
        ) : (
          externalModelDirectories.map((directory) => (
            <div
              key={directory}
              className="flex items-center justify-between gap-4 border-b border-border-subtle py-2.5"
            >
              <span className="truncate font-mono text-xs text-text-primary">{directory}</span>
              <button
                type="button"
                onClick={handleAsyncEvent(() => handleRemoveExternalDirectory(directory))}
                className={ROW_ACTION_CLASS}
                aria-label={`Remove external folder ${directory}`}
                title="Remove folder"
              >
                <X className="h-4 w-4" />
              </button>
            </div>
          ))
        )}
      </SettingsSection>

      <HuggingFaceSettings />
    </>
  );
}
