/**
 * Models — where model files live, extra folders to scan, and the catalog.
 */

import { useEffect, useMemo, useRef, useState } from 'react';

import { open } from '@tauri-apps/plugin-dialog';
import { ArrowDownToLine, Boxes, FolderPlus, X } from 'lucide-react';

import { Button, PageHeader, SettingsRow, SettingsSection } from '@/components/ui';
import { useModelDownloadPath } from '@/features/model/hooks/useModelDownloadPath';
import { useModelCatalogStore } from '@/features/model/stores/modelCatalogStore';
import { useRegisterPaletteCommands } from '@/features/palette/hooks/useRegisterPaletteCommands';
import type { PaletteCommand } from '@/features/palette/stores/paletteCommandsStore';
import { toast } from '@/stores/toastStore';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { ROW_ACTION_CLASS } from './shared';
import { useLlmSettings } from './useLlmSettings';
import { HuggingFaceSettings } from '../HuggingFaceSettings';
import { ModelCatalogBrowser } from '../ModelCatalog';


export function ModelsTab() {
  const { llmSettings, saveLlmUpdates } = useLlmSettings();

  const { modelDownloadPath, isLoadingModelDownloadPath, loadModelDownloadPath } = useModelDownloadPath();
  const [isModelCatalogExpanded, setIsModelCatalogExpanded] = useState(true);
  const [isAddingExternalDirectory, setIsAddingExternalDirectory] = useState(false);
  const selectedCatalogModel = useModelCatalogStore((state) => state.selectedModel);
  const catalogSectionRef = useRef<HTMLDivElement | null>(null);

  const externalModelDirectories = llmSettings?.externalModelDirectories ?? [];

  useEffect(() => {
    if (selectedCatalogModel && catalogSectionRef.current) {
      setIsModelCatalogExpanded(true);
      catalogSectionRef.current.scrollIntoView({
        block: 'start',
        behavior: 'smooth',
      });
    }
  }, [selectedCatalogModel]);

  const persistExternalDirectories = async (directories: string[]) => {
    if (!llmSettings) return;

    const normalized = Array.from(
      new Set(directories.map((dir) => dir.trim()).filter((dir) => dir.length > 0))
    );

    await saveLlmUpdates({
      externalModelDirectories: normalized,
    });
  };

  const handleAddExternalDirectory = async () => {
    setIsAddingExternalDirectory(true);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title: 'Select Model Folder',
      });

      if (!selected || typeof selected !== 'string') {
        return;
      }

      if (externalModelDirectories.includes(selected)) {
        toast.info('Folder already added');
        return;
      }

      await persistExternalDirectories([...externalModelDirectories, selected]);
      toast.success('External model folder added');
    } catch (error) {
      toast.error("Couldn't add that folder", {
        message: String(error),
      });
    } finally {
      setIsAddingExternalDirectory(false);
    }
  };

  const handleRemoveExternalDirectory = async (path: string) => {
    await persistExternalDirectories(
      externalModelDirectories.filter((directory) => directory !== path)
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
          setIsModelCatalogExpanded(true);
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
        title="Models"
        description="Find and download models for the way you work."
        actions={
          <>
            <Button
              type="button"
              variant="ghost"
              onClick={() => setIsModelCatalogExpanded((previous) => !previous)}
              aria-expanded={isModelCatalogExpanded}
            >
              {isModelCatalogExpanded ? 'Hide catalog' : 'Browse catalog'}
            </Button>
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
              <ArrowDownToLine className="h-3.5 w-3.5" aria-hidden="true" />
              Downloaded models
            </Button>
          </>
        }
      />

      <div ref={catalogSectionRef}>
        <SettingsSection
          title="Catalog"
          className="model-catalog-section"
        >
          {isModelCatalogExpanded ? (
            <div>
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
            </div>
          ) : null}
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
            Already have model files? Add a folder to make them available in Lattice.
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
