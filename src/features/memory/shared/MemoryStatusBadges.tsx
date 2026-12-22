import { memoryStatusLabels } from '@/features/memory/model/formatters';
import type { MemoryCatalogItemDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';

const TONE_CLASS = {
  Replaced: 'bg-[hsl(var(--text-primary)/0.06)] text-text-tertiary',
  Scheduled: 'bg-[hsl(var(--accent)/0.12)] text-[hsl(var(--accent))]',
  Expired: 'bg-[hsl(var(--warning)/0.16)] text-[hsl(var(--warning-fg))]',
};

export function MemoryStatusBadges({
  item,
}: {
  item: Pick<MemoryCatalogItemDto, 'validFrom' | 'validUntil' | 'supersededBy'>;
}) {
  return memoryStatusLabels(item).map((label) => (
    <span
      key={label}
      className={cn('rounded px-1.5 py-0.5 text-xxs font-medium', TONE_CLASS[label])}
    >
      {label}
    </span>
  ));
}
