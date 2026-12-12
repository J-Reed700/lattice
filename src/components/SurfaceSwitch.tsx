import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { cn } from '@/lib/utils';
import { surfaceHref, type SurfaceName, type SurfaceTarget } from '@/shared/surfaces';

import './surfaceSwitch.css';

const OPTIONS = [
  { id: 'explorer', label: 'Explorer' },
  { id: 'reviewer', label: 'Reviewer' },
] as const;


/**
 * Flips between Explorer and Reviewer, taking the repository, the open file and
 * the line along. Both screens put it in their header.
 */
export function SurfaceSwitch({ current, target, className }: { current: SurfaceName; target: SurfaceTarget; className?: string }) {
  const navigate = useAppNavigate();
  return (
    <NavigationTabs<SurfaceName>
      label="Explorer or Reviewer"
      appearance="segmented"
      value={current}
      options={OPTIONS}
      onValueChange={(next) => navigate(surfaceHref(next, target))}
      className={cn('surface-switch', className)}
    />
  );
}
