import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui';
import { useHubVaultsQuery } from '@/features/hub/api/queries';
import { useSpaceSensitivityChange } from '@/features/hub/hooks/useSpaceSensitivityChange';
import {
  SENSITIVITY_LEVELS,
  SENSITIVITY_META,
  type SensitivityLevel,
} from '@/features/memory/model/formatters';
import { SensitivityBadge } from '@/features/memory/shared/SensitivityBadge';

interface SpaceSensitivityControlProps {
  spaceId: string;
}

/** Compact sensitivity selector embedded in Space Settings. */
export function SpaceSensitivityControl({ spaceId }: SpaceSensitivityControlProps) {
  const vaultsQuery = useHubVaultsQuery();
  const { requestChange, isPending, confirmDialog } = useSpaceSensitivityChange();

  if (vaultsQuery.error) {
    return (
      <p role="alert" className="text-xs text-danger-fg">
        Could not load Memory Hub sensitivity: {vaultsQuery.error.message}
      </p>
    );
  }
  const vault = vaultsQuery.data?.vaults.find((v) => v.spaceId === spaceId);
  if (!vault) return null;

  return (
    <>
      <div className="space-y-1.5 rounded-lg border border-border-subtle bg-surface p-2.5">
        <div className="flex items-center justify-between gap-2">
          <span className="text-xs text-text-secondary">Memory Hub sensitivity</span>
          <SensitivityBadge sensitivity={vault.sensitivity} />
        </div>
        <Select
          value={vault.sensitivity}
          disabled={isPending}
          onValueChange={(next) => void requestChange(vault, next as SensitivityLevel)}
        >
          <SelectTrigger aria-label="Space Memory Hub sensitivity" className="h-7 text-xs">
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
      {confirmDialog}
    </>
  );
}
