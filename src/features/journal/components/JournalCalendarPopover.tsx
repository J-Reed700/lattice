import { lazy, Suspense, useMemo, useState } from 'react';

import { CalendarDays } from 'lucide-react';

import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import type { JournalEntrySummary } from '@/features/journal/hooks/useJournalEntries';

const DayPicker = lazy(() => import('react-day-picker').then((module) => ({ default: module.DayPicker })));

interface JournalCalendarPopoverProps {
  entries: JournalEntrySummary[];
  onJumpToEntry: (entryId: string) => void;
}

function startOfDay(date: Date): Date {
  const d = new Date(date);
  d.setHours(0, 0, 0, 0);
  return d;
}

/**
 * Small calendar popover anchored to an icon in the sidebar top rail.
 * Dates with at least one entry are marked; clicking jumps to the first
 * entry from that date.
 * Spec §7.
 */
export function JournalCalendarPopover({ entries, onJumpToEntry }: JournalCalendarPopoverProps) {
  const [isOpen, setIsOpen] = useState(false);

  const entryDateMap = useMemo(() => {
    const map = new Map<number, string>();
    // Iterate from oldest to newest so the *first* entry of a day wins.
    const sorted = [...entries].sort((a, b) => {
      const aT = new Date(a.updatedAt).getTime();
      const bT = new Date(b.updatedAt).getTime();
      if (Number.isNaN(aT) || Number.isNaN(bT)) return 0;
      return aT - bT;
    });
    for (const entry of sorted) {
      const d = new Date(entry.updatedAt);
      if (Number.isNaN(d.getTime())) continue;
      const key = startOfDay(d).getTime();
      if (!map.has(key)) map.set(key, entry.id);
    }
    return map;
  }, [entries]);

  const datesWithEntries = useMemo(() => [...entryDateMap.keys()].map((ts) => new Date(ts)), [entryDateMap]);

  const handleSelect = (date: Date | undefined) => {
    if (!date) return;
    const key = startOfDay(date).getTime();
    const direct = entryDateMap.get(key);
    if (direct) {
      onJumpToEntry(direct);
      setIsOpen(false);
      return;
    }
    let best: { id: string; diff: number } | null = null;
    for (const [ts, id] of entryDateMap.entries()) {
      const diff = Math.abs(ts - key);
      if (!best || diff < best.diff) best = { id, diff };
    }
    if (best) {
      onJumpToEntry(best.id);
      setIsOpen(false);
    }
  };

  return (
    <Popover open={isOpen} onOpenChange={setIsOpen}>
      <PopoverTrigger asChild>
        <button
          type="button"
          className="pressable inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg text-text-tertiary transition-[background-color,color,scale] duration-fast hover:bg-[hsl(var(--text-primary)/0.07)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          aria-label="Open date picker"
          title="Jump to date"
        >
          <CalendarDays className="h-4 w-4" strokeWidth={1.75} />
        </button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-auto rounded-xl p-3">
        {isOpen && <Suspense fallback={<div className="h-[280px] w-[280px]" aria-label="Loading calendar" />}><DayPicker
          mode="single"
          onSelect={handleSelect}
          modifiers={{ hasEntry: datesWithEntries }}
          modifiersClassNames={{
            hasEntry: 'journal-day-has-entry',
          }}
          classNames={{
            root: 'select-none',
            months: 'relative flex flex-col space-y-4',
            month: 'space-y-3',
            month_caption: 'relative flex h-7 items-center justify-center',
            caption_label: 'text-sm font-medium text-text-primary',
            nav: 'pointer-events-none absolute inset-x-0 top-0 z-10 flex h-7 items-center justify-between',
            button_previous:
              'pointer-events-auto inline-flex h-7 w-7 items-center justify-center rounded-md bg-transparent p-0 text-text-tertiary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40',
            button_next:
              'pointer-events-auto inline-flex h-7 w-7 items-center justify-center rounded-md bg-transparent p-0 text-text-tertiary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40',
            chevron: 'h-4 w-4 fill-current',
            month_grid: 'w-full border-collapse',
            weekdays: 'flex',
            weekday:
              'w-9 rounded-md text-center font-normal text-xxs uppercase tracking-[0.08em] text-text-tertiary',
            weeks: 'mt-1 flex flex-col gap-1',
            week: 'flex w-full',
            day: 'relative h-9 w-9 p-0 text-center text-sm focus-within:relative focus-within:z-20',
            day_button:
              'inline-flex h-9 w-9 items-center justify-center rounded-md p-0 font-normal text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none',
            today:
              '[&>button]:bg-accent-muted [&>button]:font-semibold [&>button]:text-accent [&>button]:hover:bg-accent-muted',
            selected:
              '[&>button]:bg-accent [&>button]:text-accent-fg [&>button]:hover:bg-accent-hover',
            outside: '[&>button]:text-text-muted [&>button]:opacity-60',
            disabled: '[&>button]:text-text-muted [&>button]:opacity-40 [&>button]:cursor-not-allowed',
            hidden: 'invisible',
          }}
        /></Suspense>}
        <style>{`
          .journal-day-has-entry {
            position: relative;
          }
          .journal-day-has-entry::after {
            content: '';
            position: absolute;
            bottom: 4px;
            left: 50%;
            transform: translateX(-50%);
            width: 4px;
            height: 4px;
            border-radius: 9999px;
            background-color: hsl(var(--accent));
          }
        `}</style>
      </PopoverContent>
    </Popover>
  );
}
