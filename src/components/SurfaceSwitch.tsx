import { FolderTree, GitCompareArrows } from 'lucide-react';

import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { cn } from '@/lib/utils';
import { surfaceHref, type SurfaceName, type SurfaceTarget } from '@/shared/surfaces';

import './surfaceSwitch.css';

const OPTIONS = [
  { id: 'explorer', label: 'Explorer', icon: <FolderTree className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" /> },
  { id: 'reviewer', label: 'Reviewer', icon: <GitCompareArrows className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" /> },
] as const;

/**
 * Flips between Explorer and Reviewer, taking the repository, the open file and
 * the line along. Both screens put it in their header; it never shrinks, and in
 * a narrow header (a container under 36rem) it shows only its icons.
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
