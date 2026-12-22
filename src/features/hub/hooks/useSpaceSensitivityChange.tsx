import { type ReactNode, useState } from 'react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import { useApi } from '@/contexts/ApiContext';
import { useHubControlMutations } from '@/features/hub/api/queries';
import { normalizeSensitivity, SENSITIVITY_META } from '@/features/memory/model/formatters';
import type { SensitivityLevel } from '@/features/memory/model/formatters';
import type { HubSensitivityImpactDto } from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

interface SpaceRef {
  spaceId: string;
  name: string;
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
  const [isChecking, setIsChecking] = useState(false);
  const [pending, setPending] = useState<PendingChange | null>(null);

  const apply = async (
    spaceId: string,
    sensitivity: SensitivityLevel,
    confirmedGainingClientIds: string[],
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
            : undefined,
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
      await apply(space.spaceId, next, []);
    } catch (error) {
      reportFailure(error);
    } finally {
      setIsChecking(false);
    }
  };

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
            ? `Changing from ${levelName(pending.impact.currentSensitivity)} to ${levelName(pending.impact.nextSensitivity)} will immediately grant read access to: ${pending.impact.gainingRead.map((c) => c.name).join(', ')}.`
            : ''
        }
        confirmLabel="Confirm change"
      />
    ),
  };
}
