import { Fragment, useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, type KeyboardEvent } from 'react';

import { Check, GitBranch, MessageSquare } from 'lucide-react';

import { useDirtyPaths } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';

import { Minimap } from './Minimap';
import { StatusBadge } from './StatusBadge';
import { useSetViewed } from '../api/queries';
import { useTangentCounts } from '../hooks/useTangentCounts';
import { directoryOf, dividersBefore, orderColumns } from '../model/columns';
import { describeFile, splitPath } from '../model/fileLabels';
import { lineStats, plural } from '../model/format';
import { isLaidOut, nextTileVertically, type TileRect } from '../model/mapNavigation';
import { biggestChange } from '../model/minimap';
import { useReviewViewStore } from '../stores/reviewViewStore';

import type { RoundRevisions } from '../model/tangents';

export interface MapGridProps {
  reviewId: string;
  snapshotId: string;
  /** Already filtered by the backend, in tree order. */
  files: readonly Wire.FileChangeDto[];
  focusedPath: string | null;
  /** The repository's folder and the round's commits: which tangents each file has. */
  root: string | null;
  round: RoundRevisions;
  /** A tile was chosen: zoom into its file. */
  onOpen: (path: string) => void;
}

const MOVES: Readonly<Record<string, number>> = { ArrowLeft: -1, ArrowRight: 1, ArrowUp: -1, ArrowDown: 1 };

/** The button that opens a file's tile. */
function tileButton(grid: HTMLElement | null, path: string | null): HTMLElement | null {
  if (!grid || path === null) return null;
  for (const tile of grid.querySelectorAll<HTMLElement>('[data-path]')) {
    if (tile.dataset.path === path) return tile.querySelector<HTMLElement>('.review-tile__open');
  }
  return null;
}

/** Where each tile is on screen, for the vertical arrows. */
function tileRects(grid: HTMLElement): TileRect[] {
  return Array.from(grid.querySelectorAll<HTMLElement>('[data-path]'), (tile) => {
    const { top, left } = tile.getBoundingClientRect();
    return { path: tile.dataset.path ?? '', top, left };
  });
}

/** How many tiles a row of the grid holds right now, which the browser decides from the width. */
function columnsOf(grid: HTMLElement): number {
  const tracks = getComputedStyle(grid).gridTemplateColumns.split(' ').filter((track) => track !== '' && track !== 'none');
  return Math.max(1, tracks.length);
}

interface FileTileProps {
  file: Wire.FileChangeDto;
  reviewId: string;
  snapshotId: string;
  /** How many tangents of the round the file has. */
  tangents: number;
  biggest: number;
  /** The file has text that is typed in and not saved (design §12.13). */
  unsaved: boolean;
  /** The file the reader is in. */
  lit: boolean;
  /** The one tile in the tab order. */
  tabbable: boolean;
  onOpen: () => void;
  onFocus: () => void;
  onToggleViewed: () => void;
}

/** One file of the map: what its column's header says, and a thumbnail of where it changed. */
function FileTile({ file, reviewId, snapshotId, tangents, biggest, unsaved, lit, tabbable, onOpen, onFocus, onToggleViewed }: FileTileProps) {
  const { directory, name } = splitPath(file.path);
  const discussions = file.openDiscussions;
  return (
    <li data-path={file.path} data-flip={file.path} data-viewed={file.viewed === 'yes' || undefined} data-lit={lit || undefined} className="review-tile">
      <button
        type="button"
        tabIndex={tabbable ? 0 : -1}
        aria-current={lit ? 'true' : undefined}
        aria-label={`${describeFile(file, tangents, unsaved)}. Zoom in`}
        title={file.path}
        className="review-tile__open"
        onClick={onOpen}
        onFocus={onFocus}
      >
        <span className="review-tile__title">
          <StatusBadge status={file.status} />
          <span className="review-tile__name">{name}</span>
        </span>
        <span className="review-tile__directory">{directory || ' '}</span>
        <Minimap file={file} reviewId={reviewId} snapshotId={snapshotId} biggest={biggest} className="review-tile__minimap" />
        <span className="review-tile__facts">
          <span className="tabular-nums">{file.added !== null && file.removed !== null ? lineStats(file.added, file.removed) : 'Not counted yet'}</span>
          {discussions > 0 && (
            <span aria-hidden="true" title={plural(discussions, 'open discussion', 'open discussions')} className="review-tile__count">
              <MessageSquare className="h-3 w-3" />
              {discussions}
            </span>
          )}
          {tangents > 0 && (
            <span aria-hidden="true" title={plural(tangents, 'tangent', 'tangents')} className="review-tile__count text-accent">
              <GitBranch className="h-3 w-3" />
              {tangents}
            </span>
          )}
          {unsaved && <span aria-hidden="true" title="Unsaved changes" className="h-1.5 w-1.5 shrink-0 rounded-full bg-accent" />}
        </span>
      </button>
      <button
        type="button"
        tabIndex={-1}
        aria-pressed={file.viewed === 'yes'}
        aria-label={`Viewed: ${file.path}`}
        title="Viewed (v)"
        className="review-tile__viewed"
        onClick={onToggleViewed}
      >
        <Check aria-hidden="true" className="h-3.5 w-3.5" strokeWidth={2.25} />
      </button>
    </li>
  );
}

/**
 * The map of the change (design §12.12): every file of the review as a tile,
 * in the order the columns have, under the name of each directory. A tile
 * carries what a column's header does (status, name, lines changed, open
 * discussions, tangents, viewed) and a thumbnail of where the file changed. It
 * is the furthest zoom: a press on a tile zooms into that file, the arrow keys
 * walk the grid, `v` marks the tile viewed.
 */
export function MapGrid({ reviewId, snapshotId, files, focusedPath, root, round, onOpen }: MapGridProps) {
  const grid = useRef<HTMLUListElement>(null);
  const columnOrder = useReviewViewStore((state) => state.columnOrder);
  const setFocusedPath = useReviewViewStore((state) => state.setFocusedPath);
  const setViewed = useSetViewed();
  const tiles = useMemo(() => orderColumns(files, columnOrder), [columnOrder, files]);
  const biggest = useMemo(() => biggestChange(files), [files]);
  // One read for every tile of the map, not one per file.
  const tangentsOf = useTangentCounts(root, round);
  // Edit is typed in the columns, which the map takes away: the files with text not yet saved are marked on their tiles.
  const unsaved = useDirtyPaths(root);
  const headings = useMemo(() => {
    const paths = tiles.map((file) => file.path);
    // In tree order a heading names each directory as it starts; in any other order it would be on every tile.
    const starts = dividersBefore(paths);
    return paths.map((_path, index) => columnOrder === 'tree' && (index === 0 || starts[index] === true));
  }, [columnOrder, tiles]);
  // One tile is in the tab order: the current one, or the first when none is.
  const tabbable = tiles.some((file) => file.path === focusedPath) ? focusedPath : (tiles[0]?.path ?? null);

  const move = (event: KeyboardEvent<HTMLUListElement>) => {
    const current = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-path]') : null;
    const at = tiles.findIndex((file) => file.path === current?.dataset.path);
    const file = tiles[at];
    if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey || !file) return;
    if (event.key === 'v') {
      event.preventDefault();
      setViewed.mutate({ reviewId, snapshotId, path: file.path, viewed: file.viewed !== 'yes' });
      return;
    }
    const step = MOVES[event.key];
    if (step === undefined) return;
    event.preventDefault();
    const vertical = event.key === 'ArrowUp' || event.key === 'ArrowDown';
    const rects = vertical ? tileRects(event.currentTarget) : [];
    let next: Wire.FileChangeDto | undefined;
    if (vertical && isLaidOut(rects)) {
      // A heading breaks the rows, so a row up or down is found by where the tiles are, not by counting columns. On
      // the first or last row there is none, and the focus stays: the count is for a grid without a layout only.
      const seen = nextTileVertically(rects, file.path, step < 0 ? -1 : 1);
      next = tiles.find((tile) => tile.path === seen);
    } else {
      const across = vertical ? columnsOf(event.currentTarget) : 1;
      next = tiles[Math.min(Math.max(at + step * across, 0), tiles.length - 1)];
    }
    if (!next) return;
    setFocusedPath(next.path);
    tileButton(grid.current, next.path)?.focus();
  };

  // Arriving from the strip, the tile of the file the reader was in is on screen and holds the focus, as its column did.
  const arrive = useEffectEvent(() => {
    const own = tileButton(grid.current, tabbable);
    if (!own) return;
    own.scrollIntoView?.({ block: 'center' });
    if (document.activeElement === document.body) own.focus({ preventScroll: true });
  });
  // Once, on arrival: the tile that is current after that is the reader's to move.
  useLayoutEffect(() => {
    arrive();
  }, []);
  // A file chosen from the list beside the map, or by scrubbing it, comes into view.
  useEffect(() => {
    tileButton(grid.current, focusedPath)?.scrollIntoView?.({ block: 'nearest' });
  }, [focusedPath]);

  return (
    <div role="region" aria-label="Map of the changed files" className="review-map">
      {/* The arrow keys are the grid's own; every tile's own buttons stay plain buttons. */}
      <ul ref={grid} className="review-map__grid" onKeyDown={move}>
        {tiles.map((file, index) => (
          <Fragment key={file.path}>
            {headings[index] && (
              <li role="presentation" className="review-map__heading">
                {directoryOf(file.path) || 'Top level'}
              </li>
            )}
            <FileTile
              file={file}
              reviewId={reviewId}
              snapshotId={snapshotId}
              tangents={tangentsOf(file)}
              biggest={biggest}
              unsaved={unsaved.includes(file.path)}
              lit={file.path === focusedPath}
              tabbable={file.path === tabbable}
              onOpen={() => onOpen(file.path)}
              onFocus={() => setFocusedPath(file.path)}
              onToggleViewed={() => setViewed.mutate({ reviewId, snapshotId, path: file.path, viewed: file.viewed !== 'yes' })}
            />
          </Fragment>
        ))}
      </ul>
    </div>
  );
}
