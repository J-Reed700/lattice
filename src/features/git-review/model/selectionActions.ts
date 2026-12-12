/**
 * What can be done with lines the reader picked (design §12.12): which of the
 * five actions apply, what each makes of the selection (a link, the anchor of
 * a tangent, the place in Explorer), and where the floating bar goes so it
 * never sits on the lines it is about. Pure: the strip and the column run the
 * actions, this decides what they mean.
 */

import type { CodeAnchor } from '@/features/code-tangents';
import type * as Wire from '@/lib/bindings';

import { lastLineOf, quoteLines, type Side } from './anchors';
import { revisionFor, type RoundRevisions } from './tangents';

import type { LineSelection } from '../stores/reviewViewStore';

export type SelectionAction = 'comment' | 'suggest' | 'ask' | 'copyLink' | 'explore';

/** In the order the bar shows them. */
export const SELECTION_ACTIONS: readonly SelectionAction[] = ['comment', 'suggest', 'ask', 'copyLink', 'explore'];

export interface ActionContext {
  side: Side;
  status: Wire.FileChangeDto['status'];
  /** The repository's folder; `null` for a change reviewed without a clone. */
  root: string | null;
  round: RoundRevisions;
}

export interface ActionState {
  enabled: boolean;
  /** Why not, for the button's title; empty when it is enabled. */
  reason: string;
}

const yes: ActionState = { enabled: true, reason: '' };
const no = (reason: string): ActionState => ({ enabled: false, reason });

/** Which actions the picked lines allow, and for each that does not, why. */
export function availableActions({ side, status, root, round }: ActionContext): Record<SelectionAction, ActionState> {
  const hasHead = status !== 'deleted';
  const onHead = side === 'head';
  return {
    comment: yes,
    suggest: !onHead || !hasHead ? no('A suggestion replaces lines of the new version') : yes,
    ask:
      root === null
        ? no('Asking needs the repository on disk')
        : revisionFor(side, round) === null && !onHead
          ? no('The old version has no commit to ask about')
          : yes,
    copyLink: yes,
    explore: root === null ? no('Explorer needs the repository on disk') : !onHead || !hasHead ? no('Explorer shows the new version of a file') : yes,
  };
}

const MAX_EXCERPT_CHARS = 6000;

/**
 * The anchor of a tangent asked about `selection`: the lines, the version they
 * are of (a commit, or `null` for the files on disk) and their text as the
 * reader saw it.
 */
export function codeAnchorFor(input: {
  root: string;
  reviewId: string;
  round: RoundRevisions;
  selection: LineSelection;
  /** The text of the side the selection is on. */
  text: string | null;
}): CodeAnchor {
  const { selection, round, text } = input;
  const lines = quoteLines(text, selection.startLine, selection.lineCount).join('\n');
  return {
    root: input.root,
    path: selection.path,
    startLine: selection.startLine,
    lineCount: selection.lineCount,
    revision: revisionFor(selection.side, round),
    excerpt: lines.length > MAX_EXCERPT_CHARS ? lines.slice(0, MAX_EXCERPT_CHARS) : lines,
    surface: 'review',
    reviewId: input.reviewId,
  };
}

/** `a.rs#L11` or `a.rs#L11-L14`: the reference a person can paste into a chat, a note or a commit message. */
export function lineReference(path: string, startLine: number, lineCount: number): string {
  const last = lastLineOf({ startLine, lineCount });
  return `${path}#L${startLine}${last > startLine ? `-L${last}` : ''}`;
}

/**
 * What "Copy link" puts on the clipboard: the lines' reference, marked when
 * they are of the old version, and where the review lives when it is of a
 * change request that has a page.
 */
export function selectionLink(selection: LineSelection, changeRequestUrl: string | null): string {
  const reference = lineReference(selection.path, selection.startLine, selection.lineCount);
  const where = selection.side === 'base' ? `${reference} (old version)` : reference;
  return changeRequestUrl ? `${where} · ${changeRequestUrl}` : where;
}

/** The query Explorer opens a file at a line from (design §12.12); the line is optional. */
export function explorerPath(root: string, path: string | null, line: number | null): string {
  const params = new URLSearchParams({ root });
  if (path !== null) params.set('path', path);
  if (path !== null && line !== null) params.set('line', String(line));
  return `/explorer?${params.toString()}`;
}

// The floating bar ---------------------------------------------------------------

/** The lines' top and bottom edges, in pixels from the top of the diff's frame; they may lie outside it. */
export interface Span {
  top: number;
  bottom: number;
}

export type FloatingPlace =
  /** Above the lines, its bottom edge `offset` pixels up from the frame's bottom. */
  | { kind: 'above'; offset: number }
  /** Below the lines, its top edge `offset` pixels from the frame's top. */
  | { kind: 'below'; offset: number }
  /** The lines fill the frame: the bar rides its top corner, out of the code's way as far as it can. */
  | { kind: 'dock' }
  /** The lines are out of view. */
  | { kind: 'hidden' };

/**
 * Where a floating element of height `room` goes against lines: above them
 * when there is room, else below, else docked. Never on the lines themselves.
 */
export function placeFloating(span: Span, frameHeight: number, room: number, gap = 8): FloatingPlace {
  // A frame that has no height has not been laid out: the bar is docked rather than lost.
  if (frameHeight <= 0) return { kind: 'dock' };
  if (span.bottom < 0 || span.top > frameHeight) return { kind: 'hidden' };
  if (span.top - gap - room >= 0) return { kind: 'above', offset: frameHeight - span.top + gap };
  if (span.bottom + gap + room <= frameHeight) return { kind: 'below', offset: span.bottom + gap };
  return { kind: 'dock' };
}
