import { useMemo, useState } from 'react';

import { Pause, Play, RefreshCw, Square } from 'lucide-react';

import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import {
  useIndexingControlMutation,
  useIndexingStatusQuery,
} from '@/features/files/hooks/useIndexingStatusQuery';
import { useRegisterPaletteCommands } from '@/features/palette/hooks/useRegisterPaletteCommands';
import type { PaletteCommand } from '@/features/palette/stores/paletteCommandsStore';
import { cn } from '@/lib/utils';

import { formatIndexingAriaLabel, shouldShowIndexingRail, shouldSpin } from './formatIndexingStatus';
import { IndexingStatusPopover } from './IndexingStatusPopover';

/**
 * The rail's indexing affordance. Renders nothing on an idle vault with no
 * failures, exactly like `HeaderDownloadsIndicator` — the rail earns its pixels
 * only while there is something to say.
 */
export function IndexingStatusRail({ compact = false }: { compact?: boolean } = {}) {
  const { data } = useIndexingStatusQuery();
  const control = useIndexingControlMutation();
  const [open, setOpen] = useState(false);

  const running = data?.status === 'scanning' || data?.status === 'processing';
  const paused = data?.paused ?? false;
  const mutate = control.mutate;

  const commands = useMemo<PaletteCommand[]>(
    () => [
      {
        id: 'indexing.pause',
        label: 'Pause indexing',
        group: 'Vault',
        icon: Pause,
        enabled: running && !paused,
        run: () => mutate('pause'),
      },
      {
        id: 'indexing.resume',
        label: 'Resume indexing',
        group: 'Vault',
        icon: Play,
        enabled: paused,
        run: () => mutate('resume'),
      },
      {
        id: 'indexing.stop',
        label: 'Stop indexing',
        group: 'Vault',
        icon: Square,
        enabled: running || paused,
        run: () => mutate('cancel'),
      },
    ],
    [running, paused, mutate],
  );
  useRegisterPaletteCommands(commands);

  if (!shouldShowIndexingRail(data) || !data) return null;

  const label = formatIndexingAriaLabel(data);
  const hasFailures = data.failures.length > 0;

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          title={label}
          aria-label={label}
          aria-expanded={open}
          className={cn(
            'group relative flex h-8 w-full items-center justify-center gap-2.5 rounded-lg px-2.5 transition-colors duration-fast',
            !compact && 'xl:justify-start',
            'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
            open
              ? 'bg-accent-muted text-accent'
              : 'text-text-tertiary hover:bg-[hsl(var(--text-primary)/0.04)] hover:text-text-primary',
          )}
        >
          <span className="relative flex h-4 w-4 shrink-0 items-center justify-center">
            <RefreshCw
              className={cn('h-4 w-4', shouldSpin(data) && 'animate-spin')}
              strokeWidth={1.6}
            />
            {hasFailures && !shouldSpin(data) ? (
              <span
                aria-hidden="true"
                className="absolute -right-0.5 -top-0.5 h-1.5 w-1.5 rounded-full bg-danger"
              />
            ) : null}
          </span>
          <span className={cn('hidden min-w-0 flex-1 truncate text-left text-ui', !compact && 'xl:block')}>
            Indexing
          </span>
        </button>
      </PopoverTrigger>
      <PopoverContent side="right" align="end" sideOffset={10} className="w-[320px] p-0">
        <IndexingStatusPopover snapshot={data} open={open} onClose={() => setOpen(false)} />
      </PopoverContent>
    </Popover>
  );
}
