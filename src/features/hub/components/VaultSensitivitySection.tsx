import { useState } from 'react';

import { Lock } from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import {
  Button,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingsRow,
  SettingsSection,
  Switch,
} from '@/components/ui';
import {
  useHubControlMutations,
  useHubSpokeStatusQuery,
  useHubVaultsQuery,
} from '@/features/hub/api/queries';
import { useSpaceSensitivityChange } from '@/features/hub/hooks/useSpaceSensitivityChange';
import {
  SENSITIVITY_LEVELS,
  SENSITIVITY_META,
  type SensitivityLevel,
} from '@/shared/memory/formatters';
import { SensitivityBadge } from '@/shared/memory/SensitivityBadge';
import { toast } from '@/stores/toastStore';

export function VaultSensitivitySection() {
  const vaultsQuery = useHubVaultsQuery();
  const spokeQuery = useHubSpokeStatusQuery();
  const { setDefaultSensitivity, setUplinkSpace } = useHubControlMutations();
  const { requestChange, isPending, confirmDialog } = useSpaceSensitivityChange();
  const [pendingDefault, setPendingDefault] = useState<SensitivityLevel | null>(null);

  const isSpoke = spokeQuery.data?.role === 'spoke';
  const overview = vaultsQuery.data;

  const applyDefaultSensitivity = async (next: SensitivityLevel) => {
    try {
      await setDefaultSensitivity.mutateAsync(next);
      toast.success('Default unfiled document sensitivity updated');
    } catch (error) {
      toast.error('Could not update default sensitivity', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  return (
    <div className="space-y-6">
      {/* One alert for both sections: the default level and the spaces come from the same read. */}
      {vaultsQuery.error && (
        <div role="alert" className="text-xs text-danger-fg">
          Could not load spaces and the default level: {vaultsQuery.error.message}
          <Button
            size="sm"
            variant="outline"
            className="ml-2"
            disabled={vaultsQuery.isFetching}
            onClick={() => void vaultsQuery.refetch()}
          >
            Retry
          </Button>
        </div>
      )}

      <SettingsSection
        title="Default vault sensitivity"
        description="Applies to unfiled documents that do not belong to any Space. If a document belongs to multiple Spaces, the highest sensitivity always wins."
      >
        <SettingsRow
          label="Unfiled documents"
          hint="Baseline sensitivity enforced by Memory Hub search and read queries."
        >
          <div className="w-40">
            <Select
              value={overview?.defaultVaultSensitivity ?? ''}
              disabled={!overview || setDefaultSensitivity.isPending}
              onValueChange={(next) => setPendingDefault(next as SensitivityLevel)}
            >
              <SelectTrigger aria-label="Default vault sensitivity">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {SENSITIVITY_LEVELS.map((lvl) => (
                  <SelectItem key={lvl} value={lvl}>
                    {SENSITIVITY_META[lvl].label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          </div>
        </SettingsRow>
      </SettingsSection>

      <SettingsSection
        title="Spaces (Vaults)"
        description="No connected app can ever read a Restricted space, and nothing from it is sent to a Hub."
      >
        <div className="py-4">
          {vaultsQuery.isPending ? (
            <p className="text-xs text-text-muted">Loading spaces…</p>
          ) : !overview ? null : overview.vaults.length === 0 ? (
            <p className="text-xs text-text-muted">No spaces found.</p>
          ) : (
            <div className="overflow-hidden rounded-xl border border-border-subtle bg-surface">
              <table className="w-full text-left text-xs">
                <thead className="border-b border-border-subtle bg-surface-sunken/50 text-xxs uppercase tracking-wider text-text-tertiary">
                  <tr>
                    <th className="px-3.5 py-2.5 font-medium">Space</th>
                    <th className="px-3 py-2.5 font-medium">Contents</th>
                    <th className="px-3 py-2.5 font-medium">Sensitivity</th>
                    {isSpoke && <th className="px-3 py-2.5 text-right font-medium">Auto-push</th>}
                  </tr>
                </thead>
                <tbody className="divide-y divide-border-subtle">
                  {overview.vaults.map((vault) => {
                    const restricted = vault.sensitivity === 'restricted';
                    const pushNoteId = `auto-push-note-${vault.spaceId}`;
                    return (
                      <tr key={vault.spaceId}>
                        <td className="px-3.5 py-2.5 font-medium text-text-primary">
                          <div className="flex items-center gap-2">
                            <span>{vault.name}</span>
                            {vault.isArchived && (
                              <span className="rounded bg-[hsl(var(--text-primary)/0.06)] px-1.5 py-0.5 text-xxs font-medium text-text-muted">
                                Archived
                              </span>
                            )}
                            {restricted && (
                              <Lock
                                className="h-3.5 w-3.5 text-[hsl(var(--danger-fg))]"
                                aria-label="Restricted vault"
                              />
                            )}
                          </div>
                        </td>
                        <td className="px-3 py-2.5 text-text-muted tabular-nums">
                          {vault.documentCount} docs · {vault.memoryCount} memories
                        </td>
                        <td className="px-3 py-2.5">
                          <div className="flex items-center gap-2">
                            <div className="w-36">
                              <Select
                                value={vault.sensitivity}
                                disabled={isPending}
                                onValueChange={(next) =>
                                  void requestChange(vault, next as SensitivityLevel)
                                }
                              >
                                <SelectTrigger
                                  aria-label={`Sensitivity for ${vault.name}`}
                                  className="h-7 text-xs"
                                >
                                  <SelectValue />
                                </SelectTrigger>
                                <SelectContent>
                                  {SENSITIVITY_LEVELS.map((lvl) => (
                                    <SelectItem key={lvl} value={lvl}>
                                      {SENSITIVITY_META[lvl].label}
                                    </SelectItem>
                                  ))}
                                </SelectContent>
                              </Select>
                            </div>
                            <SensitivityBadge sensitivity={vault.sensitivity} compact />
                          </div>
                        </td>
                        {isSpoke && (
                          <td className="px-3 py-2.5 text-right">
                            <Switch
                              // A saved "on" is kept for when the level is lowered.
                              checked={!restricted && vault.autoPushEnabled}
                              disabled={restricted || setUplinkSpace.isPending}
                              aria-label={`Auto-push ${vault.name} to Hub`}
                              aria-describedby={restricted ? pushNoteId : undefined}
                              onCheckedChange={(enabled) => {
                                void setUplinkSpace
                                  .mutateAsync({ spaceId: vault.spaceId, enabled })
                                  .catch((error: unknown) => {
                                    toast.error('Could not update auto-push setting', {
                                      message: error instanceof Error ? error.message : String(error),
                                    });
                                  });
                              }}
                            />
                            {restricted && (
                              <p id={pushNoteId} className="mt-1 text-xxs text-text-muted">
                                Never sent: this space is Restricted
                              </p>
                            )}
                          </td>
                        )}
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </div>
      </SettingsSection>

      {confirmDialog}
      <ConfirmDialog
        isOpen={pendingDefault !== null}
        onCancel={() => setPendingDefault(null)}
        onConfirm={() => {
          if (!pendingDefault) return;
          setPendingDefault(null);
          void applyDefaultSensitivity(pendingDefault);
        }}
        variant="warning"
        title="Change the level of unfiled documents?"
        message={
          pendingDefault
            ? `Every document that is in no Space will count as ${SENSITIVITY_META[pendingDefault].label}. Which clients can read them changes from their next request.`
            : ''
        }
        confirmLabel="Change level"
      />
    </div>
  );
}
