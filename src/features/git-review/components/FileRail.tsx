import { useEffect, useMemo, useRef, type PointerEvent } from 'react';

import { Check, GitBranch, MessageSquare } from 'lucide-react';

import { useDirtyPaths } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { Minimap } from './Minimap';
import { NotInRound } from './NotInRound';
import { StatusBadge } from './StatusBadge';
import { useDiscussions } from '../api/discussions';
import { useTangentCounts } from '../hooks/useTangentCounts';
import { orderColumns } from '../model/columns';
import { groupByPath, isFileGone, visibleDiscussions } from '../model/discussions';
import { describeFile, splitPath } from '../model/fileLabels';
import { plural } from '../model/format';
import { biggestChange } from '../model/minimap';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useReviewViewStore } from '../stores/reviewViewStore';

import type { RoundRevisions } from '../model/tangents';

export interface FileRailProps {
  reviewId: string;
  /** The round the files are of, for the thumbnails of what each changed and the tangents that belong in it. */
  snapshotId?: string;
  round?: RoundRevisions;
  /** The repository's folder, which the tangents of its files and the files typed in are listed by. */
  root?: string | null;
  /** The files the backend returned, in tree order; the rail lists them in the order the strip shows its columns. */
  files: readonly Wire.FileChangeDto[];
  focusedPath: string | null;
  onSelect: (path: string) => void;
  /** Dragging down the list moves through the files as the pointer passes them, without gliding. */
  onScrub?: (path: string) => void;
}

interface RailItemProps {
  file: Wire.FileChangeDto;
  reviewId: string;
  snapshotId: string;
  /** How many tangents of the round the file has. */
  tangents: number;
  biggest: number;
  current: boolean;
  /** The file has text that is typed in and not saved (design §12.13). */
  unsaved: boolean;
  onSelect: () => void;
}

/** One file of the list: its marks, its thumbnail and the way to its column. */
function RailItem({ file, reviewId, snapshotId, tangents, biggest, current, unsaved, onSelect }: RailItemProps) {
  const { directory, name } = splitPath(file.path);
  return (
    <li className="review-rail-item">
      <button
        type="button"
        data-rail-path={file.path}
        aria-current={current ? 'true' : undefined}
        aria-label={describeFile(file, tangents, unsaved)}
        title={file.path}
        onClick={onSelect}
        className={cn(
          'relative flex h-8 w-full items-center gap-2 px-2.5 pb-1 text-left text-ui text-text-secondary transition-colors duration-fast',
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
        {tangents > 0 && (
          <span
            aria-hidden="true"
            title={plural(tangents, 'tangent', 'tangents')}
            className="flex shrink-0 items-center gap-0.5 text-xs tabular-nums text-accent"
          >
            <GitBranch className="h-3 w-3" />
            {tangents}
          </span>
        )}
        {unsaved && <span aria-hidden="true" title="Unsaved changes" className="h-1.5 w-1.5 shrink-0 rounded-full bg-accent" />}
        {file.viewed === 'yes' && <Check className="h-3.5 w-3.5 shrink-0 text-success-fg" strokeWidth={2} aria-hidden="true" />}
        {file.viewed === 'changedSince' && (
          <span aria-hidden="true" title="Changed since you viewed it" className="h-1.5 w-1.5 shrink-0 rounded-full bg-warning-fg" />
        )}
        <Minimap file={file} reviewId={reviewId} snapshotId={snapshotId} biggest={biggest} className="review-rail-item__minimap" />
      </button>
    </li>
  );
}

/** The file under a point, for scrubbing: jsdom and other environments without layout have none. */
function pathAt(x: number, y: number): string | null {
  if (typeof document.elementFromPoint !== 'function') return null;
  return document.elementFromPoint(x, y)?.closest<HTMLElement>('[data-rail-path]')?.dataset.railPath ?? null;
}

/**
 * The files as a filmstrip (design §12.12), in the order the strip shows its
 * columns: each a small tile with its status, its name, a thumbnail of where
 * it changed, dots for its open discussions and tangents, and a check once it
 * is viewed. Pressing one scrolls the strip to its column; dragging down the
 * list scrubs through them; the focused column stays lit and in view. Under
 * it, "Not in this round" lists the discussions on files the round no longer
 * has, which no column shows, so it is there even when the round has no files
 * left.
 */
export function FileRail({ reviewId, snapshotId = '', round, root = null, files, focusedPath, onSelect, onScrub }: FileRailProps) {
  const list = useRef<HTMLUListElement>(null);
  const order = useReviewViewStore((state) => state.columnOrder);
  const columns = useMemo(() => orderColumns(files, order), [files, order]);
  const scrub = useRef<{ last: string; moved: boolean } | null>(null);
  const suppressClick = useRef(false);
  const discussions = useDiscussions(reviewId);
  const unsaved = useDirtyPaths(root);
  const hideResolved = useDiscussionViewStore((state) => state.hideResolved);
  const biggest = useMemo(() => biggestChange(files), [files]);
  // One read for every file of the list, not one per file.
  const tangentsOf = useTangentCounts(root, round);
  const gone = useMemo(() => {
    const byPath = groupByPath(visibleDiscussions((discussions.data ?? []).filter(isFileGone), hideResolved));
    return [...byPath].sort(([a], [b]) => a.localeCompare(b)).flatMap(([, discussionsOfFile]) => discussionsOfFile);
  }, [discussions.data, hideResolved]);

  useEffect(() => {
    // jsdom has no scrollIntoView.
    list.current?.querySelector('[aria-current="true"]')?.scrollIntoView?.({ block: 'nearest' });
  }, [focusedPath]);

  if (files.length === 0 && gone.length === 0) return null;

  const startScrub = (event: PointerEvent<HTMLUListElement>) => {
    if (event.button !== 0 || !onScrub) return;
    const start = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-rail-path]')?.dataset.railPath : undefined;
    scrub.current = start ? { last: start, moved: false } : null;
  };
  const moveScrub = (event: PointerEvent<HTMLUListElement>) => {
    const current = scrub.current;
    if (!current || !onScrub) return;
    if (event.buttons === 0) {
      scrub.current = null;
      return;
    }
    const over = pathAt(event.clientX, event.clientY);
    if (over === null || over === current.last) return;
    current.last = over;
    // Once the drag leaves the file it started on, the list keeps the pointer even when it leaves the list. It is not
    // taken on pointer down: a captured pointer sends the click to the list instead of the row's button.
    if (!current.moved) event.currentTarget.setPointerCapture?.(event.pointerId);
    current.moved = true;
    onScrub(over);
  };
  const endScrub = () => {
    // The click that follows a scrub is not a choice of the file the pointer ended on.
    if (scrub.current?.moved) {
      suppressClick.current = true;
      setTimeout(() => {
        suppressClick.current = false;
      }, 0);
    }
    scrub.current = null;
  };

  return (
    <nav
      aria-label="Files in this review"
      className="flex w-[232px] shrink-0 flex-col border-r border-border-subtle bg-surface-sunken/70"
    >
      <ul
        ref={list}
        className="min-h-0 flex-1 overflow-y-auto py-1.5"
        onPointerDown={startScrub}
        onPointerMove={moveScrub}
        onPointerUp={endScrub}
        onPointerCancel={endScrub}
      >
        {columns.map((file) => (
          <RailItem
            key={file.path}
            file={file}
            reviewId={reviewId}
            snapshotId={snapshotId}
            tangents={tangentsOf(file)}
            biggest={biggest}
            current={file.path === focusedPath}
            unsaved={unsaved.includes(file.path)}
            onSelect={() => {
              if (!suppressClick.current) onSelect(file.path);
            }}
          />
        ))}
      </ul>
      <NotInRound reviewId={reviewId} discussions={gone} />
    </nav>
  );
}
