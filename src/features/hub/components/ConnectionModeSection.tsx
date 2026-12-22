import { useState } from 'react';

import { Button, SettingsSection } from '@/components/ui';
import {
  useHubControlMutations,
  useHubHostStatusQuery,
  useHubSpokeStatusQuery,
} from '@/features/hub/api/queries';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

import { HostServerSettings } from './HostServerSettings';
import { asForwarding, SpokeConnectionSettings } from './SpokeConnectionSettings';
import { StopSyncDialog } from './StopSyncDialog';

const ROLES = [
  {
    id: 'hub',
    title: 'Hub / Standalone',
    body: 'Keeps the main library here and answers the AI apps you authorize, such as Claude Code or Cursor.',
  },
  {
    id: 'spoke',
    title: 'Spoke',
    body: 'Sends new files and memories to a Hub on another machine. AI apps connect to that Hub instead.',
  },
] as const;

type Role = (typeof ROLES)[number]['id'];

export function ConnectionModeSection() {
  const hostQuery = useHubHostStatusQuery();
  const spokeQuery = useHubSpokeStatusQuery();
  const { saveSpokeConfig } = useHubControlMutations();
  const [roleAfterSync, setRoleAfterSync] = useState<Role | null>(null);

  const host = hostQuery.data;
  const spoke = spokeQuery.data;
  const role = spoke?.role === 'spoke' ? 'spoke' : 'hub';
  const error = hostQuery.error ?? spokeQuery.error;

  const switchRole = async (nextRole: Role) => {
    setRoleAfterSync(null);
    if (!spoke) return;
    try {
      await saveSpokeConfig.mutateAsync({
        role: nextRole,
        // The saved address, never one still being typed.
        hubUrl: spoke.hubUrl,
        token: null,
        memoryForwarding: nextRole === 'spoke' ? asForwarding(spoke.memoryForwarding) : 'off',
      });
      toast.success(nextRole === 'hub' ? 'This device is now a Hub' : 'This device is now a Spoke');
    } catch (switchError) {
      toast.error('Could not switch mode', {
        message: switchError instanceof Error ? switchError.message : String(switchError),
      });
    }
  };

  const chooseRole = (nextRole: Role) => {
    if (!spoke || nextRole === role) return;
    if (spoke.pullSync.state === 'running') setRoleAfterSync(nextRole);
    else void switchRole(nextRole);
  };

  return (
    <div className="space-y-6">
      <SettingsSection
        title="Instance role"
        description="Keep everything on this device, or connect it to an always-on Hub."
      >
        <div className="grid grid-cols-2 gap-3 py-4">
          {ROLES.map((opt) => {
            const selected = spoke !== undefined && role === opt.id;
            return (
              <button
                key={opt.id}
                type="button"
                aria-pressed={selected}
                disabled={!spoke || saveSpokeConfig.isPending}
                onClick={() => chooseRole(opt.id)}
                className={cn(
                  'rounded-xl border p-3.5 text-left transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                  selected
                    ? 'border-accent bg-accent/8 ring-1 ring-accent/25'
                    : 'border-border-subtle bg-surface hover:border-border-default',
                )}
              >
                <p className="text-sm font-semibold text-text-primary">{opt.title}</p>
                <p className="mt-1 text-xs leading-relaxed text-text-muted">{opt.body}</p>
              </button>
            );
          })}
        </div>
      </SettingsSection>

      {error && (
        <div role="alert" className="text-xs text-danger-fg">
          Could not read the Memory Hub settings: {error.message}
          <Button
            size="sm"
            variant="outline"
            className="ml-2"
            onClick={() => void Promise.all([hostQuery.refetch(), spokeQuery.refetch()])}
          >
            Retry
          </Button>
        </div>
      )}

      {role === 'hub'
        ? host && <HostServerSettings host={host} />
        : spoke && <SpokeConnectionSettings spoke={spoke} />}

      <StopSyncDialog
        isOpen={roleAfterSync !== null}
        confirmLabel="Stop and switch"
        onCancel={() => setRoleAfterSync(null)}
        onConfirm={() => {
          if (roleAfterSync) void switchRole(roleAfterSync);
        }}
      />
    </div>
  );
}
