import type * as Wire from '@/lib/bindings';

import { fileName } from './chatFocus';

import type { LineSelection } from '../stores/reviewViewStore';

/**
 * Where a line reference in the chat points (design §10.7), and what the page
 * does about it: scroll the column that already shows the lines, or open the
 * file read-only beside the strip.
 */

export type Side = 'base' | 'head';

/** A version of a file the strip has no column for. */
export type ReferenceSource =
  | { kind: 'snapshot'; snapshotId: string; side: Side; path: string }
  | { kind: 'commit'; commit: string; path: string }
  | { kind: 'disk'; path: string };

/** A read-only column the reader asked for; `nonce` makes a second click on the same lines scroll again. */
export interface ReferenceRequest {
  source: ReferenceSource;
  lines: Wire.LinesDto | null;
  nonce: number;
}

export type RevealPlan =
  /** The strip shows this file: scroll to the lines and mark them on `side`. */
  | { kind: 'column'; path: string; side: Side; lines: Wire.LinesDto | null }
  | { kind: 'reference'; source: ReferenceSource; lines: Wire.LinesDto | null };

/** What the page shows now, which decides where a reference opens. */
export interface RevealContext {
  /** The round on screen. */
  snapshotId: string;
  /** What the head of that round is: `commit`, `index` or `worktree`. */
  headKind: string;
  /** The columns the strip shows, after the filter. */
  paths: ReadonlySet<string>;
}

/** A reference to a version the review read: in a column when it is the round on screen and its file is shown. */
export function planRevision(target: Wire.RevisionTargetDto, lines: Wire.LinesDto | null, context: RevealContext): RevealPlan {
  if (target.at === 'inSnapshot') {
    if (target.snapshotId === context.snapshotId && context.paths.has(target.path)) {
      return { kind: 'column', path: target.path, side: target.side, lines };
    }
    return {
      kind: 'reference',
      source: { kind: 'snapshot', snapshotId: target.snapshotId, side: target.side, path: target.path },
      lines,
    };
  }
  return { kind: 'reference', source: { kind: 'commit', commit: target.commit, path: target.path }, lines };
}

/**
 * A reference to a file as it is on disk. When the head of the round on screen
 * is the working tree, the head side of its column is that file; otherwise
 * the disk holds something the review does not show, so it opens on its own.
 */
export function planOnDisk(path: string, lines: Wire.LinesDto | null, context: RevealContext): RevealPlan {
  if (context.headKind === 'worktree' && context.paths.has(path)) return { kind: 'column', path, side: 'head', lines };
  return { kind: 'reference', source: { kind: 'disk', path }, lines };
}

/** The lines of a reference as the store's selection, which the column paints; `null` for a reference to a whole file. */
export function selectionFor(path: string, side: Side, lines: Wire.LinesDto | null): LineSelection | null {
  if (!lines) return null;
  const first = Math.max(1, Math.min(lines.first, lines.last));
  const last = Math.max(first, lines.first, lines.last);
  return { path, side, startLine: first, lineCount: last - first + 1 };
}

const shortCommit = (commit: string): string => commit.slice(0, 7);

/** A read-only column's title: `a.rs at an earlier round (base)`, `a.rs at d4e5f6a`, `a.rs on disk`. */
export function referenceTitle(source: ReferenceSource): string {
  const name = fileName(source.path);
  switch (source.kind) {
    case 'snapshot':
      return `${name} at an earlier round (${source.side})`;
    case 'commit':
      return `${name} at ${shortCommit(source.commit)}`;
    case 'disk':
      return `${name} on disk`;
  }
}

/** A stable identity for a source, so the column reads again only when the source changes. */
export function sourceKey(source: ReferenceSource): string {
  switch (source.kind) {
    case 'snapshot':
      return `snapshot:${source.snapshotId}:${source.side}:${source.path}`;
    case 'commit':
      return `commit:${source.commit}:${source.path}`;
    case 'disk':
      return `disk:${source.path}`;
  }
}

/** What a read-only column shows: the text, or the reason there is none. */
export interface ReadableText {
  text: string | null;
  /** Why there is no text, in words for the reader; `null` when there is some. */
  message: string | null;
}

/** One side of a file as the review read it. A side that is not there means the file did not exist in that version. */
export function readableSide(side: Wire.FileSideDto | null | undefined): ReadableText {
  if (!side) return { text: null, message: "That file didn't exist in that version." };
  if (side.binary) return { text: null, message: "That's a binary file, so there are no lines to show." };
  if (side.tooLarge) return { text: null, message: 'That file is too large to show here.' };
  if (side.text === null) return { text: null, message: "That file couldn't be read." };
  return { text: side.text, message: null };
}

/** A file as the folder holds it on disk. */
export function readableDisk(file: Wire.ExplorerFileDto): ReadableText {
  if (file.binary) return { text: null, message: "That's a binary file, so there are no lines to show." };
  if (file.tooLarge) return { text: null, message: 'That file is too large to show here.' };
  if (file.text === null) return { text: null, message: "That file couldn't be read." };
  return { text: file.text, message: null };
}
