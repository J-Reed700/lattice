import { useEffect, useRef, type RefObject } from 'react';

import { useSearchParams } from 'react-router';

import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { useReviewViewStore } from '../stores/reviewViewStore';

import type { ColumnStripHandle } from '../components/ColumnStrip';

export interface OpenAtFileOptions {
  /** The files of the round are on screen, so the strip can be asked to move. */
  ready: boolean;
  /** The round's head is the files on disk, which the reader may have changed since the round was read. */
  readsDisk: boolean;
  stale: boolean;
  refreshing: boolean;
  refresh: () => void;
  /** The files the columns show. */
  files: readonly Wire.FileChangeDto[];
  /** Number of changed files hidden by the active filter, if any. */
  hiddenCount?: number;
  /** Clears the active filter so hidden changed files become visible. */
  onClearFilter?: () => void;
  strip: RefObject<ColumnStripHandle | null>;
}

/**
 * Arriving from Explorer (design §12.12): `?path=` names the file the reader
 * was in, `?line=` the line. The review reads the files on disk again first,
 * when it is of them and has fallen behind (they were changed in Explorer's
 * window, perhaps), then focuses the column and brings the line to the
 * middle. A file that has no changes is said so, not guessed at. The two
 * parameters are used up once the file is shown, so a reload does not move the
 * reader again.
 */
export function useOpenAtFile({
  ready,
  readsDisk,
  stale,
  refreshing,
  refresh,
  files,
  hiddenCount = 0,
  onClearFilter,
  strip,
}: OpenAtFileOptions): void {
  const [params, setParams] = useSearchParams();
  const path = params.get('path');
  const asked = Number.parseInt(params.get('line') ?? '', 10);
  const line = Number.isFinite(asked) && asked > 0 ? asked : null;
  const refreshed = useRef(false);

  useEffect(() => {
    if (path === null || !ready) return;
    if (readsDisk && stale && !refreshed.current) {
      // What Explorer showed is what is on disk now: the round is read again before the file is looked for in it.
      refreshed.current = true;
      refresh();
      return;
    }
    // Once read again (or if that failed), the round on screen is the one to look in.
    if (readsDisk && refreshing) return;
    const file = files.find((candidate) => candidate.path === path);
    if (file) {
      useReviewViewStore.getState().setFocusedPath(path);
      const side = file.status === 'deleted' ? 'base' : 'head';
      if (line === null) strip.current?.scrollToPath(path, false);
      else strip.current?.revealLines(path, side, line, 1);
    } else if (hiddenCount > 0) {
      toast.info(`${path} is not in the filtered changes`, {
        message: `${hiddenCount} changed ${hiddenCount === 1 ? 'file is' : 'files are'} hidden by the active filter.`,
        ...(onClearFilter ? { action: { label: 'Clear filter', onClick: onClearFilter } } : {}),
      });
    } else {
      toast.info(`${path} has no changes in this review`);
    }
    setParams(
      (current) => {
        const next = new URLSearchParams(current);
        next.delete('path');
        next.delete('line');
        return next;
      },
      { replace: true },
    );
  }, [files, hiddenCount, line, onClearFilter, path, readsDisk, ready, refresh, refreshing, setParams, stale, strip]);
}
