import { useMemo } from 'react';

import { Download } from 'lucide-react';

import { aggregateDownloads } from '@/features/model/hooks/useAggregatedDownloads';
import { useDownloadState } from '@/features/model/hooks/useDownloadState';
import { cn } from '@/lib/utils';

import { progressOf, sectionsOf, toEntries } from './downloadSections';

/**
 * The way into the downloads drawer, in the sidebar rail, with how far the ones
 * in progress have come, or the paused ones when nothing else is. It lives here and not over the page: anything floating
 * in a corner covers what the page keeps there, such as the chat's Send button.
 *
 * Renders nothing until something was downloaded, so the rail stays clean, or
 * went wrong, which the drawer explains. Sized to match `NavButton`
 * (`h-8 rounded-lg`) so it sits flush in the nav column.
 */
export function HeaderDownloadsIndicator({ compact = false }: { compact?: boolean } = {}) {
  const { downloads, isDrawerOpen, toggleDrawer, listenerError } = useDownloadState();

  // Read off the drawer's own sections, so the two never show different numbers for the same downloads.
  const { count, percentage, paused } = useMemo(() => {
    const { aggregated, standalone } = aggregateDownloads(downloads);
    const sections = sectionsOf(toEntries(aggregated, standalone));
    const shown = sections.find(({ id }) => id === 'progress') ?? sections.find(({ id }) => id === 'paused');
    const entries = shown?.entries ?? [];
    return { count: entries.length, percentage: progressOf(entries).percentage, paused: shown?.id === 'paused' };
  }, [downloads]);
  const hasFailure = listenerError !== null || downloads.some((download) => download.state === 'Failed');

  if (downloads.length === 0 && listenerError === null) return null;

  const active = count > 0;
  const notes = [
    ...(active ? [`${count} ${paused ? 'paused' : 'in progress'}`] : []),
    ...(active && percentage !== null ? [`${Math.floor(percentage)}%`] : []),
    ...(hasFailure ? ['has failures'] : []),
  ];
  const label = notes.length > 0 ? `Downloads (${notes.join(', ')})` : 'Downloads';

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
        {hasFailure && (
          <span className="absolute -left-1 -top-0.5 h-1.5 w-1.5 rounded-full bg-danger" aria-hidden="true" />
        )}
      </span>

      <span className={cn('hidden min-w-0 flex-1 truncate text-left text-ui', !compact && 'xl:block')}>
        Downloads
      </span>

      {active && (
        <>
          {percentage !== null && (
            <span className={cn('hidden text-xs tabular-nums', !compact && 'xl:block')}>{Math.floor(percentage)}%</span>
          )}
          <span
            className={cn(
              'absolute right-1 top-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-accent px-1 text-xxs font-semibold tabular-nums leading-none text-accent-fg',
              !compact && 'xl:static',
            )}
          >
            {count}
          </span>
          <span className="absolute inset-x-2.5 bottom-0 h-0.5 overflow-hidden rounded-full bg-[hsl(var(--text-primary)/0.08)]" aria-hidden="true">
            {percentage === null ? (
              <span className={cn('block h-full w-1/3 rounded-full bg-accent opacity-60', !paused && 'animate-pulse motion-reduce:animate-none')} />
            ) : (
              <span
                data-testid="downloads-progress"
                className="block h-full rounded-full bg-accent transition-[width] duration-300 ease-out motion-reduce:transition-none"
                style={{ width: `${percentage}%` }}
              />
            )}
          </span>
        </>
      )}
    </button>
  );
}
