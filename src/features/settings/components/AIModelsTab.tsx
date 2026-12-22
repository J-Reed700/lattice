/**
 * AIModelsTab — "Models & Roles".
 *
 * Unified inventory of every usable model — local files on this computer,
 * self-hosted server connections, and configured cloud models — and the task
 * roles each powers (Chat, Utility, Embedding, Learning, Verifier).
 */

import { useMemo, useState } from 'react';

import { EmptyState } from '@/components/EmptyState/EmptyState';
import {
  Button,
  PageHeader,
  SettingsSection,
  SidebarSearch,
  TooltipProvider,
} from '@/components/ui';
import { useActiveModels } from '@/features/model/hooks/useActiveModels';
import type { ModelRef } from '@/lib/bindings';
import { useSettingsQuery } from '@/shared/settings/useSettingsQuery';
import type { LLMSettings } from '@/types/api/settings';
import { isCloudProvider, sameModelRef } from '@/utils/chatModelSelection';

import { CloudMetaRow } from './modelRoles/CloudMetaRow';
import { LearningModelBanner } from './modelRoles/LearningModelBanner';
import { LeftoverEmbeddingFilesRow } from './modelRoles/LeftoverEmbeddingFilesRow';
import { LlamaCppMetaRow } from './modelRoles/LlamaCppMetaRow';
import { LocalContextWindowRow } from './modelRoles/LocalContextWindowRow';
import { LocalModelRow } from './modelRoles/LocalModelRow';
import { LocalModelRowSkeleton } from './modelRoles/LocalModelRowSkeleton';
import { ModelRolesProvider, useModelRoles } from './modelRoles/ModelRolesContext';
import { OllamaMetaRow } from './modelRoles/OllamaMetaRow';
import { RoleOverview } from './modelRoles/RoleOverview';

type CloudModelRef = Extract<ModelRef, { kind: 'cloud' }>;

/** Each configured cloud model once, with the roles it fills. */
function configuredCloudModels(
  llm: LLMSettings | undefined,
): Array<{ ref: CloudModelRef; roles: string[] }> {
  const rows: Array<{ ref: CloudModelRef; roles: string[] }> = [];
  const add = (ref: CloudModelRef, role: string) => {
    const existing = rows.find((row) => sameModelRef(row.ref, ref));
    if (existing) existing.roles.push(role);
    else rows.push({ ref, roles: [role] });
  };
  if (llm && isCloudProvider(llm.provider) && llm.model.trim()) {
    add({ kind: 'cloud', provider: llm.provider, model: llm.model.trim() }, 'Chat model');
  }
  if (llm?.utilityModel?.kind === 'cloud') add(llm.utilityModel, 'Utility model');
  if (llm?.learningModel?.kind === 'cloud') add(llm.learningModel, 'Learning model');
  if (llm?.verifierModel?.kind === 'cloud') add(llm.verifierModel, 'Verifier model');
  return rows;
}

function AIModelsTabContent() {
  const { localModels, isLoading, error, refresh } = useModelRoles();
  const { data: settings } = useSettingsQuery();
  const [searchQuery, setSearchQuery] = useState('');
  const { activeModels } = useActiveModels();
  const cloudModels = configuredCloudModels(settings?.llm);

  const q = searchQuery.trim().toLowerCase();
  const filteredLocal = useMemo(() => {
    if (!q) return localModels;
    return localModels.filter(
      (m) => m.model_name.toLowerCase().includes(q) || m.model_id.toLowerCase().includes(q),
    );
  }, [localModels, q]);

  /** A row names its id only when the name does not say which model it is, or why the search found it. */
  const needsId = (model: (typeof localModels)[number]) =>
    (q !== '' && !model.model_name.toLowerCase().includes(q)) ||
    localModels.some((other) => other.id !== model.id && other.model_name === model.model_name);

  const connectedCount =
    (activeModels?.llama_cpp ? 1 : 0) +
    (activeModels?.ollama ? 1 : 0) +
    cloudModels.length;

  const meta = isLoading
    ? undefined
    : connectedCount > 0
      ? `${localModels.length} local · ${connectedCount} connected`
      : `${localModels.length} ${localModels.length === 1 ? 'local model' : 'local models'}`;

  const browseCatalog = () =>
    window.dispatchEvent(new CustomEvent('settings:navigate-tab', { detail: { tab: 'models' } }));
  const openConnections = () =>
    window.dispatchEvent(new CustomEvent('settings:navigate-tab', { detail: { tab: 'chat' } }));

  return (
    <>
      <PageHeader
        title="Models & Roles"
        meta={meta}
        description="Choose which local, self-hosted, or cloud models power each task."
      />

      <RoleOverview />

      <LearningModelBanner />

      <SettingsSection
        title="On this computer"
        actions={
          <>
            {localModels.length > 0 ? (
              <SidebarSearch
                value={searchQuery}
                onChange={setSearchQuery}
                placeholder="Search local models"
                className="w-52"
              />
            ) : null}
            <Button type="button" variant="outline" size="sm" onClick={browseCatalog}>
              Browse catalog
            </Button>
          </>
        }
      >
        {localModels.length > 0 ? <LocalContextWindowRow models={localModels} /> : null}

        <div>
          {isLoading ? (
            Array.from({ length: 4 }).map((_, i) => <LocalModelRowSkeleton key={i} />)
          ) : (
            <>
              {filteredLocal.map((model) => (
                <LocalModelRow key={model.id} model={model} showId={needsId(model)} />
              ))}
              <LeftoverEmbeddingFilesRow />
              {searchQuery && filteredLocal.length === 0 ? (
                <div className="border-b border-border-subtle py-3 text-sm text-text-muted">
                  No models match &ldquo;{searchQuery}&rdquo;.
                </div>
              ) : null}
            </>
          )}
        </div>

        {!isLoading && error ? (
          <EmptyState
            title="Couldn't load your models."
            description={error}
            action={{ label: 'Try again', onClick: () => void refresh() }}
          />
        ) : null}

        {!isLoading && !error && localModels.length === 0 ? (
          <EmptyState
            title="No local models downloaded."
            description="Download a model from the catalog to run it on this computer, or connect a server."
          />
        ) : null}
      </SettingsSection>

      {!isLoading ? (
        <SettingsSection
          title="Connected servers & cloud"
          description="Models served by your configured self-hosted servers and cloud API keys."
          actions={
            <Button type="button" variant="outline" size="sm" onClick={openConnections}>
              Manage connections
            </Button>
          }
        >
          {activeModels?.llama_cpp ? <LlamaCppMetaRow /> : null}
          {activeModels?.ollama ? <OllamaMetaRow /> : null}
          {cloudModels.map(({ ref, roles }) => (
            <CloudMetaRow key={`${ref.provider}/${ref.model}`} modelRef={ref} roles={roles} />
          ))}
          {connectedCount === 0 ? (
            <p className="border-b border-border-subtle py-3 text-sm text-text-muted">Nothing connected yet.</p>
          ) : null}
        </SettingsSection>
      ) : null}
    </>
  );
}

export function AIModelsTab() {
  return (
    <TooltipProvider delayDuration={300}>
      <ModelRolesProvider>
        <AIModelsTabContent />
      </ModelRolesProvider>
    </TooltipProvider>
  );
}
