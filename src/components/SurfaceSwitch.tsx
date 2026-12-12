import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { cn } from '@/lib/utils';

import './surfaceSwitch.css';

/** The two screens that read a repository's code: a folder beside a chat, and a change one file at a time. */
export type SurfaceName = 'explorer' | 'reviewer';

/** What a flip carries to the other screen. */
export interface SurfaceTarget {
  /** The repository's folder, as an absolute path. */
  root: string | null;
  /** The open file, relative to `root`. Carried only with a root. */
  path?: string | null;
  /** The line in that file, 1-based. Carried only with a path. */
  line?: number | null;
}

const OPTIONS = [
  { id: 'explorer', label: 'Explorer' },
  { id: 'reviewer', label: 'Reviewer' },
] as const;

/**
 * The address of a surface with the repository, the file and the line in its
 * query: the one way the screens tell each other what they are looking at, so
 * neither imports the other. A screen reads them when it opens and leaves them
 * out of the address afterwards.
 */
export function surfaceHref(surface: SurfaceName, { root, path, line }: SurfaceTarget): string {
  const base = surface === 'explorer' ? '/explorer' : '/review';
  const params = new URLSearchParams();
  if (root) {
    params.set('root', root);
    if (path) {
      params.set('path', path);
      if (line && line >= 1) params.set('line', String(Math.floor(line)));
    }
  }
  const query = params.toString();
  return query ? `${base}?${query}` : base;
}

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
