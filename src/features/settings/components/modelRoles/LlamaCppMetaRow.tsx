/**
 * LlamaCppMetaRow — OpenAI-compatible self-hosted server row in Models & Roles.
 *
 * Represents the saved OpenAI-compatible (`/v1` — llama.cpp, vLLM, LM Studio,
 * mlx_lm, LiteLLM) server connection. Supports assigning Chat, Utility,
 * Learning, and Verifier roles, vision declaration, and context window limits.
 */

import { useState } from 'react';

import { Network, SlidersHorizontal } from 'lucide-react';

import { IconButton } from '@/components/ui';
import { cn } from '@/lib/utils';
import {
  CONNECTION_ROLES,
  roleDescriptor,
  type ConnectionRole,
  type RoleId,
} from '@/shared/settings/roleConfig';
import {
  useSettingsQuery,
  useUpdateSettingsMutation,
} from '@/shared/settings/useSettingsQuery';
import { toast } from '@/stores/toastStore';
import { modelRefLabel, sameModelRef } from '@/utils/chatModelSelection';

import { ConnectionRolesDialog } from './ConnectionRolesDialog';
import { LearningWindowNotice } from './LearningWindowNotice';
import { useModelRoles } from './ModelRolesContext';
import { ActiveRoleBadge, RoleToggle } from './RoleButton';
import { ModelVisionDeclaration } from '../AITab/VisionDeclarationEditor';

const NOT_CONFIGURED = 'Set a server URL and model in Connections first';

export function LlamaCppMetaRow() {
  const { data: settings } = useSettingsQuery();
  const { mutateAsync: updateSettings } = useUpdateSettingsMutation();
  const { assignUtilityReference, activeModels, models } = useModelRoles();
  const [showConfigModal, setShowConfigModal] = useState(false);
  const [pendingRole, setPendingRole] = useState<RoleId | null>(null);

  const connection = settings?.llm.llamaCpp;
  const url = connection?.url.trim() ?? '';
  const model = connection?.model.trim() ?? '';
  const servedRef = activeModels?.llama_cpp ?? null;
  const isConfigured = servedRef !== null;
  const held: Record<ConnectionRole, boolean> = {
    chat: sameModelRef(activeModels?.chat[0], servedRef),
    utility: sameModelRef(settings?.llm.utilityModel, servedRef),
    learning: sameModelRef(settings?.llm.learningModel, servedRef),
    verifier: sameModelRef(settings?.llm.verifierModel, servedRef),
  };
  const chatRef = activeModels?.chat[0] ?? null;
  const activeRoles = CONNECTION_ROLES.filter((id) => held[id]).map(roleDescriptor);

  const run = async (role: RoleId, action: () => Promise<void>) => {
    if (pendingRole) return;
    setPendingRole(role);
    try {
      await action();
    } catch (error) {
      toast.error(`Failed to set ${role} role`, {
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setPendingRole(null);
    }
  };

  // Chat switches the provider, so it turns off only by choosing another one.
  // The others toggle both ways, like the role buttons on a downloaded model.
  const toggle = (role: ConnectionRole) =>
    run(role, async () => {
      if (!servedRef) return;
      const on = !held[role];
      switch (role) {
        case 'chat':
          await updateSettings({ category: 'llm', updates: { provider: 'llamacpp' } });
          return;
        case 'utility':
          await assignUtilityReference(on ? servedRef : null);
          return;
        case 'learning':
          await updateSettings({
            category: 'llm',
            updates: { learningModel: on ? servedRef : null },
          });
          return;
        case 'verifier':
          await updateSettings({
            category: 'llm',
            updates: { verifierModel: on ? servedRef : null },
          });
      }
    });

  const goToConnections = () => {
    window.dispatchEvent(new CustomEvent('settings:navigate-tab', { detail: { tab: 'chat' } }));
  };

  const meta = model ? `Model · ${model}` : 'No model selected';

  return (
    <div className="border-b border-border-subtle py-4">
      <div className="connected-model-row group flex items-center gap-3">
        <span className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-surface-raised text-accent">
          <Network className="h-4 w-4" aria-hidden="true" />
        </span>
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-medium text-text-primary">
            OpenAI-compatible server
          </div>
          {url ? <div className="truncate font-mono text-xs text-text-muted">{url}</div> : null}
          <p className="mt-1 wrap-break-word text-xs text-text-muted">{meta}</p>
          {settings?.llm.provider === 'auto' && !held.chat && chatRef ? (
            <p className="mt-1 text-xs text-text-muted">
              Chat runs on {modelRefLabel(chatRef, models)} under Auto. Select Chat to always use
              this connection.
            </p>
          ) : null}
          {held.learning ? <LearningWindowNotice model={servedRef} savedWindow={null} /> : null}
        </div>

        <div className="flex shrink-0 flex-wrap items-center justify-end gap-1.5">
          {activeRoles.map((role) => (
            <ActiveRoleBadge key={role.id} roleId={role.id} label={role.label} />
          ))}

          <div
            className={cn(
              'flex items-center gap-1.5',
              activeRoles.length > 0 && 'ml-1 border-l border-border-subtle pl-1.5',
            )}
          >
            <IconButton
              label="Configure model"
              data-roles={CONNECTION_ROLES.join(' ')}
              onClick={() => setShowConfigModal(true)}
            >
              <SlidersHorizontal />
            </IconButton>
            <button
              type="button"
              onClick={goToConnections}
              className="shrink-0 text-xs text-text-secondary transition-colors duration-fast hover:text-text-primary"
            >
              Edit connection
            </button>
          </div>
        </div>
      </div>
      {servedRef ? (
        <div className="mt-3 pl-12">
          <ModelVisionDeclaration modelRef={servedRef} />
        </div>
      ) : null}

      {showConfigModal ? (
        <ConnectionRolesDialog
          title="OpenAI-compatible server"
          servedLabel="Connected model"
          served={model || 'No model selected'}
          detail={url || undefined}
          hint="Choose which tasks this connection powers. Role changes take effect immediately."
          onClose={() => setShowConfigModal(false)}
        >
          {CONNECTION_ROLES.map((id) => (
            <RoleToggle
              key={id}
              role={roleDescriptor(id)}
              active={held[id]}
              disabled={!servedRef || (id === 'chat' && held.chat)}
              pending={pendingRole !== null}
              title={
                !isConfigured
                  ? NOT_CONFIGURED
                  : id === 'chat' && held.chat
                    ? 'Selected for chat'
                    : undefined
              }
              onToggle={() => void toggle(id)}
            />
          ))}
        </ConnectionRolesDialog>
      ) : null}
    </div>
  );
}
