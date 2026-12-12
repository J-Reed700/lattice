import { useLayoutEffect, useMemo, useRef } from 'react';

import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { useCachedDiff } from '../hooks/useCachedDiff';
import { MINIMAP_CELLS, minimapCells, minimapGradient, sizeGradient, type MinimapCell } from '../model/minimap';
import { useReviewViewStore } from '../stores/reviewViewStore';

export interface MinimapProps {
  file: Pick<Wire.FileChangeDto, 'path' | 'status' | 'added' | 'removed'>;
  reviewId: string;
  snapshotId: string;
  /** The most lines any file of the review changed: what the size bar is drawn against. */
  biggest: number;
  /** `to bottom` draws the file's lines down the strip, as a thumbnail of the page. */
  direction?: 'to right' | 'to bottom';
  className?: string;
}

const WHOLE: Record<'added' | 'removed', MinimapCell[]> = {
  added: Array.from({ length: MINIMAP_CELLS }, () => ({ added: 1, removed: 0 })),
  removed: Array.from({ length: MINIMAP_CELLS }, () => ({ added: 0, removed: 1 })),
};

/**
 * A file's change as a thin strip (design §12.12): where along the file its
 * changes fall, as hunks, once its diff has been read; until then, only how
 * big the change is, from the counts the list already has. It never reads a
 * diff to draw itself.
 */
export function Minimap({ file, reviewId, snapshotId, biggest, direction = 'to right', className }: MinimapProps) {
  const options = useReviewViewStore((state) => state.diffOptions);
  const diff = useCachedDiff({ reviewId, snapshotId, path: file.path, options });
  const { added, removed, status } = file;
  const background = useMemo(() => {
    const changes = diff?.diff.changes ?? [];
    if (diff && changes.length > 0) {
      if (diff.head === null) return minimapGradient(WHOLE.removed, direction);
      if (diff.base === null) return minimapGradient(WHOLE.added, direction);
      return minimapGradient(minimapCells(changes, diff.head.lineCount), direction);
    }
    // An added or deleted file is one block, whatever its size.
    if (status === 'added') return minimapGradient(WHOLE.added, direction);
    if (status === 'deleted') return minimapGradient(WHOLE.removed, direction);
    return sizeGradient(added, removed, biggest, direction);
  }, [added, biggest, diff, direction, removed, status]);

  // The gradient goes in as a custom property that the stylesheet paints with, so it is one write and no style the page parses.
  const strip = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    strip.current?.style.setProperty('--review-minimap', background);
  }, [background]);

  return <span ref={strip} aria-hidden="true" className={cn('review-minimap', className)} />;
}
