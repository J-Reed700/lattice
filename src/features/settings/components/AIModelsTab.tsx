/**
 * AIModelsTab — "Models & Roles".
 *
 * Unified inventory of every usable model — local files on this computer,
 * self-hosted server connections, and configured cloud models — and the task
 * roles each powers (Chat, Utility, Embedding, Learning, Verifier).
 */

import { useMemo, useState } from 'react';

import { ArrowUpRight, HardDrive, Network } from 'lucide-react';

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
import type { LLMSettings } from '@/types/api/settings';
import { isCloudProvider, sameModelRef } from '@/utils/chatModelSelection';

import { useSettingsQuery } from '../hooks/useSettingsQuery';
import { CloudMetaRow } from './modelRoles/CloudMetaRow';
import { LearningModelBanner } from './modelRoles/LearningModelBanner';
import { LeftoverEmbeddingFilesRow } from './modelRoles/LeftoverEmbeddingFilesRow';
import { LlamaCppMetaRow } from './modelRoles/LlamaCppMetaRow';
import { LocalContextWindowRow } from './modelRoles/LocalContextWindowRow';
import { LocalModelRow } from './modelRoles/LocalModelRow';
import { LocalModelRowSkeleton } from './modelRoles/LocalModelRowSkeleton';
import { ModelRolesProvider, useModelRoles } from './modelRoles/ModelRolesContext';
import { OllamaMetaRow } from './modelRoles/OllamaMetaRow';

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

  const filteredLocal = useMemo(() => {
    const q = searchQuery.trim().toLowerCase();
    if (!q) return localModels;
    return localModels.filter(
      (m) => m.model_name.toLowerCase().includes(q) || m.model_id.toLowerCase().includes(q),
    );
  }, [localModels, searchQuery]);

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
        actions={
          <>
            <Button type="button" variant="ghost" onClick={openConnections}>
              Connections
            </Button>
            <Button type="button" variant="outline" onClick={browseCatalog}>
              Browse catalog
              <ArrowUpRight className="ml-2 h-4 w-4" aria-hidden="true" />
            </Button>
          </>
        }
      />

      <div className="mb-6 flex flex-wrap gap-x-5 gap-y-1.5 border-y border-border-subtle py-2.5 text-xs leading-relaxed text-text-secondary">
        <span>
          <strong className="font-medium text-text-primary">Chat</strong> · Conversations
        </span>
        <span>
          <strong className="font-medium text-text-primary">Utility</strong> · Background tasks
        </span>
        <span>
          <strong className="font-medium text-text-primary">Embedding</strong> · Library search
        </span>
        <span>
          <strong className="font-medium text-text-primary">Learning</strong> · Lessons and study
          decks
        </span>
        <span>
          <strong className="font-medium text-text-primary">Verifier</strong> · Lesson statement
          audits
        </span>
      </div>

      <LearningModelBanner />

      <SettingsSection
        title="On this computer"
        actions={<HardDrive className="h-4 w-4 text-text-muted" aria-hidden="true" />}
      >
        {localModels.length > 0 ? <LocalContextWindowRow models={localModels} /> : null}
        {localModels.length > 0 ? (
          <div className="border-b border-border-subtle py-3">
            <SidebarSearch
              value={searchQuery}
              onChange={setSearchQuery}
              placeholder="Search local models"
            />
          </div>
        ) : null}

        <div>
          {isLoading ? (
            Array.from({ length: 4 }).map((_, i) => <LocalModelRowSkeleton key={i} />)
          ) : (
            <>
              {filteredLocal.map((model) => (
                <LocalModelRow key={model.id} model={model} />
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

      {!isLoading && connectedCount > 0 ? (
        <SettingsSection
          title="Connected servers & cloud"
          description="Models served by your configured self-hosted servers and cloud API keys."
          actions={<Network className="h-4 w-4 text-text-muted" aria-hidden="true" />}
        >
          {activeModels?.llama_cpp ? <LlamaCppMetaRow /> : null}
          {activeModels?.ollama ? <OllamaMetaRow /> : null}
          {cloudModels.map(({ ref, roles }) => (
            <CloudMetaRow key={`${ref.provider}/${ref.model}`} modelRef={ref} roles={roles} />
          ))}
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
