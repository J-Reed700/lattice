import { useEffect, useEffectEvent, type RefObject } from 'react';

import { setReviewThreadHost } from '@/features/chat';
import type * as Wire from '@/lib/bindings';

import { gitReviewFocus } from '../model/chatFocus';
import {
  planOnDisk,
  planRevision,
  selectionFor,
  type ReferenceRequest,
  type RevealPlan,
  type Side,
} from '../model/reference';
import { useReviewViewStore } from '../stores/reviewViewStore';

import type { Filter } from '../model/filter';

/**
 * What the host asks of the column strip: to scroll to a column, and, when the
 * strip can, to its lines on one side.
 */
interface RevealingStrip {
  scrollToPath: (path: string) => void;
  revealLines?: (path: string, side: Side, startLine: number, lineCount: number) => void;
}

export interface UseReviewThreadHostOptions {
  reviewId: string;
  /** The repository folder this review belongs to; `null` for forge-only reviews or before loading. */
  root?: string | null;
  /** The round on screen; `null` until the review has loaded, when there is nothing to point at yet. */
  snapshotId: string | null;
  headKind: Wire.HeadKindDto | null;
  /** What the reader filtered the columns by, which a turn tells the model; `null` before it is known. */
  filter: Filter | null;
  /** The files the strip shows, after the filter. */
  shownPaths: ReadonlySet<string>;
  strip: RefObject<RevealingStrip | null>;
  /** A reference to something the strip has no column for: show it read-only. */
  onReference: (request: Omit<ReferenceRequest, 'nonce'>) => void;
}

/**
 * Registers the review page with Chat while it is open (design §12.6): the
 * focus each turn from the review's thread carries, and where an answer's line
 * references open. A reference to a column on screen scrolls to it and marks
 * the lines on their side; any other opens read-only beside the strip.
 *
 * Registered once and cleared on unmount; what it reads is the page as it is
 * when a turn is sent or a reference is clicked.
 */
export function useReviewThreadHost({
  reviewId,
  root = null,
  snapshotId,
  headKind,
  filter,
  shownPaths,
  strip,
  onReference,
}: UseReviewThreadHostOptions): void {
  const currentRoot = useEffectEvent(() => root);
  const focusFor = useEffectEvent((id: string): Wire.GitReviewFocusDto | null => {
    if (id !== reviewId || snapshotId === null) return null;
    const { focusedPath, selection, visiblePaths } = useReviewViewStore.getState();
    return gitReviewFocus({ reviewId, snapshotId, focusedPath, selection, visiblePaths, filter });
  });

  const show = useEffectEvent((plan: RevealPlan) => {
    if (plan.kind === 'reference') {
      onReference({ source: plan.source, lines: plan.lines });
      return;
    }
    const view = useReviewViewStore.getState();
    view.setFocusedPath(plan.path);
    const selection = selectionFor(plan.path, plan.side, plan.lines);
    // The lines are marked as a selection, which is also what the next message carries.
    if (selection) view.setSelection(selection);
    // Showing lines brings their column to the edge too, at once; asked first, a glide to the column would be cut short by it.
    const revealLines = selection ? strip.current?.revealLines : undefined;
    if (selection && revealLines) revealLines(plan.path, plan.side, selection.startLine, selection.lineCount);
    else strip.current?.scrollToPath(plan.path);
  });

  const context = useEffectEvent(() =>
    snapshotId === null || headKind === null ? null : { snapshotId, headKind, paths: shownPaths },
  );

  const reveal = useEffectEvent((target: Wire.RevisionTargetDto, range: Wire.LinesDto | null) => {
    const now = context();
    if (now) show(planRevision(target, range, now));
  });

  const revealOnDisk = useEffectEvent((path: string, range: Wire.LinesDto | null) => {
    const now = context();
    if (now) show(planOnDisk(path, range, now));
  });

  useEffect(() => {
    setReviewThreadHost({
      root: () => currentRoot(),
      focusFor: (id) => focusFor(id),
      reveal: (target, range) => reveal(target, range),
      revealOnDisk: (path, range) => revealOnDisk(path, range),
    });
    return () => setReviewThreadHost(null);
  }, []);
}
