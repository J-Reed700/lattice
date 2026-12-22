import { type ReactNode, useState } from 'react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import { useApi } from '@/contexts/ApiContext';
import { useHubControlMutations, useHubSpokeStatusQuery } from '@/features/hub/api/queries';
import type { HubSensitivityImpactDto } from '@/lib/bindings';
import { normalizeSensitivity, SENSITIVITY_META } from '@/shared/memory/formatters';
import type { SensitivityLevel } from '@/shared/memory/formatters';
import { toast } from '@/stores/toastStore';

interface SpaceRef {
  spaceId: string;
  name: string;
  sensitivity: string;
  autoPushEnabled: boolean;
}

interface PendingChange extends SpaceRef {
  next: SensitivityLevel;
  impact: HubSensitivityImpactDto;
}

interface SpaceSensitivityChange {
  requestChange: (space: SpaceRef, next: SensitivityLevel) => Promise<void>;
  isPending: boolean;
  confirmDialog: ReactNode;
}

const levelName = (raw: string) => SENSITIVITY_META[normalizeSensitivity(raw)].label;

function reportFailure(error: unknown) {
  toast.error('Sensitivity not changed', {
    message: error instanceof Error ? error.message : String(error),
  });
}

/**
 * Changes a space's sensitivity, asking first when a client would gain read
 * access. When who gains access cannot be worked out, nothing is changed.
 */
export function useSpaceSensitivityChange(): SpaceSensitivityChange {
  const api = useApi();
  const { setSpaceSensitivity } = useHubControlMutations();
  const isSpoke = useHubSpokeStatusQuery().data?.role === 'spoke';
  const [isChecking, setIsChecking] = useState(false);
  const [pending, setPending] = useState<PendingChange | null>(null);

  /**
   * A saved auto-push waits while a space is Restricted: what to say when that
   * ends. Only a Spoke sends, and only documents as they are added.
   */
  const pushNote = (space: SpaceRef, next: SensitivityLevel) =>
    isSpoke && space.sensitivity === 'restricted' && next !== 'restricted' && space.autoPushEnabled
      ? 'Auto-push is still on for this space: documents you add from now on are sent to the Hub.'
      : undefined;

  const apply = async (
    spaceId: string,
    sensitivity: SensitivityLevel,
    confirmedGainingClientIds: string[],
    note?: string,
  ) => {
    try {
      const { losingRead } = await setSpaceSensitivity.mutateAsync({
        spaceId,
        sensitivity,
        confirmedGainingClientIds,
      });
      toast.success('Sensitivity updated', {
        message:
          losingRead.length > 0
            ? `${losingRead.length} client${losingRead.length === 1 ? '' : 's'} can no longer read this space.`
            : note,
      });
    } catch (error) {
      reportFailure(error);
    }
  };

  const requestChange = async (space: SpaceRef, next: SensitivityLevel) => {
    setIsChecking(true);
    try {
      const preview = await api.hubPreviewSensitivityChange(space.spaceId, next);
      if (!preview.ok) throw new Error(preview.error);
      if (preview.data.gainingRead.length > 0) {
        setPending({ ...space, next, impact: preview.data });
        return;
      }
      // No question to put it in, so it goes with the confirmation of the change.
      await apply(space.spaceId, next, [], pushNote(space, next));
    } catch (error) {
      reportFailure(error);
    } finally {
      setIsChecking(false);
    }
  };

  const resumes = pending && pushNote(pending, pending.next);

  return {
    requestChange,
    isPending: isChecking || setSpaceSensitivity.isPending,
    confirmDialog: (
      <ConfirmDialog
        isOpen={pending !== null}
        onCancel={() => setPending(null)}
        onConfirm={() => {
          if (!pending) return;
          setPending(null);
          // Exactly the clients named in the message: anyone newer is refused.
          void apply(
            pending.spaceId,
            pending.next,
            pending.impact.gainingRead.map((c) => c.id),
          );
        }}
        variant="warning"
        title={`Lower sensitivity of “${pending?.name ?? ''}”?`}
        message={
          pending
            ? `Changing from ${levelName(pending.impact.currentSensitivity)} to ${levelName(pending.impact.nextSensitivity)} will immediately grant read access to: ${pending.impact.gainingRead.map((c) => c.name).join(', ')}.${resumes ? ` ${resumes}` : ''}`
            : ''
        }
        confirmLabel="Confirm change"
      />
    ),
  };
}
