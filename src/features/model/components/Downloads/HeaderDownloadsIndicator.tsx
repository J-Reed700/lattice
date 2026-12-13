import { useMemo } from 'react';

import { Download } from 'lucide-react';

import { useDownloadState } from '@/features/model/hooks/useDownloadState';
import { cn } from '@/lib/utils';

/**
 * Sidebar-rail affordance for the downloads drawer.
 *
 * Renders nothing when the store is empty so the rail stays clean for users who
 * have never downloaded a model. Sized to match `NavButton` (`h-8 rounded-lg`)
 * so it sits flush in the nav column.
 */
export function HeaderDownloadsIndicator({ compact = false }: { compact?: boolean } = {}) {
  const {
    downloadsMap: downloads,
    activeDownloadsSet: activeDownloads,
    isDrawerOpen,
    toggleDrawer,
  } = useDownloadState();

  const hasFailure = useMemo(
    () => Array.from(downloads.values()).some((d) => d.state === 'Failed'),
    [downloads]
  );

  const totalCount = downloads.size;
  const activeCount = activeDownloads.size;

  if (totalCount === 0) return null;

  const badgeCount = activeCount > 0 ? activeCount : null;
  const label =
    activeCount > 0
      ? `Downloads (${activeCount} active)`
      : hasFailure
        ? 'Downloads (has failures)'
        : 'Downloads';

  return (
    <button
      type="button"
      onClick={toggleDrawer}
      title={label}
      aria-label={label}
      aria-expanded={isDrawerOpen}
      className={cn(
        'group relative flex h-8 w-full items-center justify-center gap-2.5 rounded-lg px-2.5 transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
        !compact && 'xl:justify-start',
        isDrawerOpen
          ? 'bg-accent-muted text-accent'
          : 'text-text-tertiary hover:bg-[hsl(var(--text-primary)/0.04)] hover:text-text-primary',
      )}
    >
      <span className="relative flex h-4 w-4 shrink-0 items-center justify-center">
        <Download className="h-4 w-4" strokeWidth={1.6} />
        {badgeCount === null && hasFailure && (
          <span
            className="absolute -right-0.5 -top-0.5 h-1.5 w-1.5 rounded-full bg-danger"
            aria-hidden="true"
          />
        )}
      </span>

      <span className={cn('hidden min-w-0 flex-1 truncate text-left text-ui', !compact && 'xl:block')}>
        Downloads
      </span>

      {badgeCount !== null && (
        <span
          className={cn(
            'flex h-4 min-w-4 items-center justify-center rounded-full bg-accent px-1 text-[10px] font-semibold tabular-nums leading-none text-accent-fg',
            compact ? 'absolute right-1 top-1' : 'absolute right-1 top-1 xl:static xl:ml-auto',
          )}
        >
          {badgeCount > 9 ? '9+' : badgeCount}
        </span>
      )}
    </button>
  );
}
