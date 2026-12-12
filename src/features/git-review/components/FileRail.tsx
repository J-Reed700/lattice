import { useEffect, useMemo, useRef } from 'react';

import { Check } from 'lucide-react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { StatusBadge } from './StatusBadge';
import { orderColumns } from '../model/columns';
import { statusLabel } from '../model/filter';
import { useReviewViewStore } from '../stores/reviewViewStore';

export interface FileRailProps {
  /** The files the backend returned, in tree order; the rail lists them in the order the strip shows its columns. */
  files: readonly Wire.FileChangeDto[];
  focusedPath: string | null;
  onSelect: (path: string) => void;
}

/** The file's marks, in words, for the button's name. */
function describeFile(file: Wire.FileChangeDto): string {
  const marks = [statusLabel(file.status)];
  if (file.viewed === 'yes') marks.push('viewed');
  if (file.viewed === 'changedSince') marks.push('changed since viewed');
  return `${file.path}, ${marks.join(', ').toLowerCase()}`;
}

/**
 * A thin list of the columns, in their order: status, name and whether it is
 * viewed. Pressing one scrolls the strip to its column; the focused column
 * stays marked and in view.
 */
export function FileRail({ files, focusedPath, onSelect }: FileRailProps) {
  const list = useRef<HTMLUListElement>(null);
  const order = useReviewViewStore((state) => state.columnOrder);
  const columns = useMemo(() => orderColumns(files, order), [files, order]);

  useEffect(() => {
    // jsdom has no scrollIntoView.
    list.current?.querySelector('[aria-current="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [focusedPath]);

  return (
    <nav
      aria-label="Files in this review"
      className="flex w-[232px] shrink-0 flex-col border-r border-border-subtle bg-surface-sunken/70"
    >
      <ul ref={list} className="min-h-0 flex-1 overflow-y-auto py-1.5">
        {columns.map((file) => {
          const slash = file.path.lastIndexOf('/');
          const name = file.path.slice(slash + 1);
          const directory = slash > 0 ? file.path.slice(0, slash) : '';
          return (
            <li key={file.path} className="review-rail-item">
              <button
                type="button"
                aria-current={file.path === focusedPath ? 'true' : undefined}
                aria-label={describeFile(file)}
                title={file.path}
                onClick={() => onSelect(file.path)}
                className={cn(
                  'flex h-7 w-full items-center gap-2 px-2.5 text-left text-ui text-text-secondary transition-colors duration-fast',
                  'hover:bg-[hsl(var(--text-primary)/0.05)] hover:text-text-primary',
                  'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring',
                  'aria-[current=true]:bg-accent-muted aria-[current=true]:text-text-primary',
                )}
              >
                <StatusBadge status={file.status} />
                <span className="min-w-0 flex-1 truncate">
                  <span className={cn(file.viewed === 'yes' && 'text-text-muted')}>{name}</span>
                  {directory !== '' && <span className="ml-1.5 text-xs text-text-muted">{directory}</span>}
                </span>
                {file.viewed === 'yes' && <Check className="h-3.5 w-3.5 shrink-0 text-success-fg" strokeWidth={2} aria-hidden="true" />}
                {file.viewed === 'changedSince' && (
                  <span aria-hidden="true" title="Changed since you viewed it" className="h-1.5 w-1.5 shrink-0 rounded-full bg-warning-fg" />
                )}
              </button>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}
