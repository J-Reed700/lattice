/**
 * RoleOverview — the model each role runs on now, at the top of Models &
 * Roles. It answers "what is Lattice using?" without reading every row for
 * its badges. It reads what the backend resolved for Chat and Utility, so a
 * role that falls back shows what it falls back to.
 */

import type { ModelRef } from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { ROLES, type RoleId } from '@/shared/settings/roleConfig';
import { modelRefLabel, remoteOption } from '@/utils/chatModelSelection';

import { useModelRoles } from './ModelRolesContext';

type RoleHolder =
  | { kind: 'loading' }
  | { kind: 'model'; name: string }
  /** No model of its own; `text` says what that means for the role. */
  | { kind: 'none'; text: string };

function useRoleHolder(): (role: RoleId) => RoleHolder {
  const { models, llmSettings, activeModels, activeModelsFailed, isLoading } = useModelRoles();

  const holderOf = (ref: ModelRef | null | undefined, unset: string): RoleHolder => {
    if (!ref) return { kind: 'none', text: unset };
    return {
      kind: 'model',
      name: ref.kind === 'local' ? modelRefLabel(ref, models) : remoteOption(ref, llmSettings).triggerLabel,
    };
  };

  return (role) => {
    if (isLoading || !llmSettings) return { kind: 'loading' };
    // Only these two depend on what the backend resolved.
    const unresolved: RoleHolder = activeModelsFailed ? { kind: 'none', text: "Couldn't check" } : { kind: 'loading' };
    switch (role) {
      case 'chat':
        if (!activeModels) return unresolved;
        return holderOf(activeModels.chat[0], 'Not set');
      case 'utility':
        if (!activeModels) return unresolved;
        // Utility work runs on the chat model while it has none of its own.
        return holderOf(activeModels.utility[0], activeModels.chat.length > 0 ? 'Same as Chat' : 'Not set');
      case 'embedding': {
        const model = models.find((candidate) => candidate.is_active_for_embedding);
        return model ? { kind: 'model', name: model.model_name || model.model_id } : { kind: 'none', text: 'Not set' };
      }
      case 'learning':
        return holderOf(llmSettings.learningModel, 'Not set');
      case 'verifier':
        return holderOf(llmSettings.verifierModel, 'Not set');
    }
  };
}

export function RoleOverview() {
  const holderFor = useRoleHolder();
  return (
    <dl
      aria-label="Model for each role"
      className="mb-6 grid grid-cols-[repeat(auto-fit,minmax(9.5rem,1fr))] gap-x-5 gap-y-4 rounded-xl border border-border-subtle bg-surface px-5 py-4"
    >
      {ROLES.map((role) => {
        const holder = holderFor(role.id);
        const text = holder.kind === 'model' ? holder.name : holder.kind === 'none' ? holder.text : '…';
        return (
          <div key={role.id} className="min-w-0">
            <dt className="text-xs font-medium text-text-tertiary">{role.label}</dt>
            <dd
              title={holder.kind === 'model' ? holder.name : undefined}
              className={cn('mt-1 truncate text-ui font-medium', holder.kind === 'model' ? 'text-text-primary' : 'text-text-muted')}
            >
              {text}
            </dd>
            <dd className="mt-0.5 text-xs text-text-tertiary">{role.purpose}</dd>
          </div>
        );
      })}
    </dl>
  );
}
