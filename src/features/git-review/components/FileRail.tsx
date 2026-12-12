import { useEffect, useMemo, useRef } from 'react';

import { Check, MessageSquare } from 'lucide-react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { NotInRound } from './NotInRound';
import { StatusBadge } from './StatusBadge';
import { useDiscussions } from '../api/discussions';
import { orderColumns } from '../model/columns';
import { groupByPath, isFileGone, visibleDiscussions } from '../model/discussions';
import { statusLabel } from '../model/filter';
import { plural } from '../model/format';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useReviewViewStore } from '../stores/reviewViewStore';

export interface FileRailProps {
  reviewId: string;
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
  if (file.openDiscussions > 0) marks.push(plural(file.openDiscussions, 'open discussion', 'open discussions'));
  return `${file.path}, ${marks.join(', ').toLowerCase()}`;
}

/**
 * A thin list of the columns, in their order: status, name, whether it is
 * viewed and how many discussions are open on it. Pressing one scrolls the
 * strip to its column; the focused column stays marked and in view. Under it,
 * "Not in this round" lists the discussions on files the round no longer has,
 * which no column shows, so it is there even when the round has no files left.
 */
export function FileRail({ reviewId, files, focusedPath, onSelect }: FileRailProps) {
  const list = useRef<HTMLUListElement>(null);
  const order = useReviewViewStore((state) => state.columnOrder);
  const columns = useMemo(() => orderColumns(files, order), [files, order]);
  const discussions = useDiscussions(reviewId);
  const hideResolved = useDiscussionViewStore((state) => state.hideResolved);
  const gone = useMemo(() => {
    const byPath = groupByPath(visibleDiscussions((discussions.data ?? []).filter(isFileGone), hideResolved));
    return [...byPath].sort(([a], [b]) => a.localeCompare(b)).flatMap(([, discussionsOfFile]) => discussionsOfFile);
  }, [discussions.data, hideResolved]);

  useEffect(() => {
    // jsdom has no scrollIntoView.
    list.current?.querySelector('[aria-current="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [focusedPath]);

  if (files.length === 0 && gone.length === 0) return null;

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
                {file.openDiscussions > 0 && (
                  <span
                    aria-hidden="true"
                    title={plural(file.openDiscussions, 'open discussion', 'open discussions')}
                    className="flex shrink-0 items-center gap-0.5 text-xs tabular-nums text-text-muted"
                  >
                    <MessageSquare className="h-3 w-3" />
                    {file.openDiscussions}
                  </span>
                )}
                {file.viewed === 'yes' && <Check className="h-3.5 w-3.5 shrink-0 text-success-fg" strokeWidth={2} aria-hidden="true" />}
                {file.viewed === 'changedSince' && (
                  <span aria-hidden="true" title="Changed since you viewed it" className="h-1.5 w-1.5 shrink-0 rounded-full bg-warning-fg" />
                )}
              </button>
            </li>
          );
        })}
      </ul>
      <NotInRound reviewId={reviewId} discussions={gone} />
    </nav>
  );
}
