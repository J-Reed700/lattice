/**
 * Discussions as the columns read them (design §4.4, §12.4, §12.8): pure
 * functions over the backend's `DiscussionDto`s. The backend decides what a
 * discussion is, which of its lines moved and whether it is outdated; this
 * decides how they are grouped, ordered and worded for reading.
 */

import type * as Wire from '@/lib/bindings';

import { anchorPath, lastLineOf, type NoteInfo, type Side } from './anchors';
import { plural } from './format';

export type CommentKind = Wire.CommentDto['kind'];

/** The kinds a comment may be, in the order the composer offers them. */
export const COMMENT_KINDS: ReadonlyArray<{ kind: CommentKind; label: string }> = [
  { kind: 'comment', label: 'Comment' },
  { kind: 'question', label: 'Question' },
  { kind: 'must_fix', label: 'Must fix' },
  { kind: 'nit', label: 'Nit' },
  { kind: 'praise', label: 'Praise' },
];

export const kindLabel = (kind: CommentKind): string => COMMENT_KINDS.find((entry) => entry.kind === kind)?.label ?? kind;

/** How a comment's author is named: the reader is "You", the model "Assistant", anyone else a person on the code host. */
export const authorLabel = (author: string): string =>
  author === 'user' ? 'You' : author === 'assistant' ? 'Assistant' : 'Code host';

/** Whether this build's comment may be edited or deleted here: the reader's own and the assistant's, not the code host's. */
export const canChangeComment = (comment: Pick<Wire.CommentDto, 'author'>): boolean =>
  comment.author === 'user' || comment.author === 'assistant';

/**
 * What an edit does to a comment's suggestion, given the one it had and the one the composer ended with: nothing
 * when they are the same, the removal of it when the reader took it away, else the new text. The text may be
 * empty, which asks for the lines to go; it is not a removal.
 */
export function suggestionEdit(before: string | null, after: string | null): Wire.SuggestionEditDto {
  if (after === null) return before === null ? { action: 'keep' } : { action: 'remove' };
  return after === before ? { action: 'keep' } : { action: 'replace', text: after };
}

export const isDraft = (comment: Pick<Wire.CommentDto, 'status'>): boolean => comment.status === 'draft';
export const draftsOf = (discussion: Pick<Wire.DiscussionDto, 'comments'>): Wire.CommentDto[] =>
  discussion.comments.filter(isDraft);
export const hasDrafts = (discussion: Pick<Wire.DiscussionDto, 'comments'>): boolean => discussion.comments.some(isDraft);
export const draftIdsOf = (discussions: readonly Pick<Wire.DiscussionDto, 'comments'>[]): string[] =>
  discussions.flatMap((discussion) => draftsOf(discussion).map((comment) => comment.id));

/** Its file is not in the round: there is no column for it, and the file list names it apart. */
export const isFileGone = (discussion: Pick<Wire.DiscussionDto, 'anchorStatus'>): boolean =>
  discussion.anchorStatus === 'file_gone';

export const isResolved = (discussion: Pick<Wire.DiscussionDto, 'state'>): boolean => discussion.state === 'resolved';

/** The lines it was written on changed in a later round: it is shown as a quote at the top of its column. */
export const isOutdated = (discussion: Pick<Wire.DiscussionDto, 'anchorStatus'>): boolean =>
  discussion.anchorStatus === 'outdated';

/** "lines 11–12 (head)", "line 4 (base)". */
export function anchorLabel(anchor: Pick<Wire.AnchorDto, 'side' | 'startLine' | 'lineCount'>): string {
  const last = lastLineOf(anchor);
  const lines = last === anchor.startLine ? `line ${anchor.startLine}` : `lines ${anchor.startLine}–${last}`;
  return `${lines} (${anchor.side})`;
}

/**
 * Whether a comment's suggestion can be put in the file (design §12.13): it is the reader's or the model's (a
 * draft is accepted as it is applied), on lines of the new version that are still where the discussion says,
 * in a thread that began here and not on the code host.
 */
export function canApplySuggestion(
  discussion: Pick<Wire.DiscussionDto, 'anchor' | 'anchorStatus' | 'origin'>,
  comment: Pick<Wire.CommentDto, 'author' | 'suggestion'>,
): boolean {
  return (
    comment.suggestion !== null &&
    comment.author !== 'forge' &&
    discussion.origin === 'local' &&
    discussion.anchor.side === 'head' &&
    (discussion.anchorStatus === 'current' || discussion.anchorStatus === 'moved')
  );
}

/** The first line of a comment, cut to `max` characters, for a one-line summary. */
export function excerpt(body: string, max = 90): string {
  const first = body.trim().split('\n')[0]?.trim() ?? '';
  return first.length > max ? `${first.slice(0, max - 1).trimEnd()}…` : first;
}

export const commentCount = (discussion: Pick<Wire.DiscussionDto, 'comments'>): string =>
  plural(discussion.comments.length, 'comment', 'comments');

/** What the gutter marker and the folded line say of a discussion. */
export function noteOf(discussion: Wire.DiscussionDto, folded: boolean): NoteInfo {
  const tone = hasDrafts(discussion) ? 'draft' : isResolved(discussion) ? 'resolved' : 'open';
  return {
    tone,
    count: discussion.comments.length,
    folded,
    label: `Discussion, ${commentCount(discussion)}, ${tone}. ${folded ? 'Press to show it.' : 'Press to fold it.'}`,
    preview: discussion.comments[0] ? `${authorLabel(discussion.comments[0].author)}: ${excerpt(discussion.comments[0].body, 160)}` : undefined,
  };
}

/** Whether a discussion shows open when the reader has not folded or unfolded it: resolved ones fold. */
export const isOpen = (folds: Readonly<Record<string, boolean>>, discussion: Pick<Wire.DiscussionDto, 'id' | 'state'>): boolean =>
  folds[discussion.id] ?? discussion.state === 'open';

/**
 * What "Hide resolved" leaves: a resolved discussion goes, unless a draft in
 * it still waits for the reader, who has not seen what the model wrote.
 */
export const visibleDiscussions = (discussions: readonly Wire.DiscussionDto[], hideResolved: boolean): Wire.DiscussionDto[] =>
  hideResolved ? discussions.filter((discussion) => !isResolved(discussion) || hasDrafts(discussion)) : [...discussions];

/** A file's discussions in the order they are read: by the lines they are on, then by when they were started. */
const byPlace = (a: Wire.DiscussionDto, b: Wire.DiscussionDto): number =>
  a.anchor.startLine - b.anchor.startLine || a.createdAt - b.createdAt;

/** The review's discussions by the file they are on, each file's in reading order. */
export function groupByPath(discussions: readonly Wire.DiscussionDto[]): Map<string, Wire.DiscussionDto[]> {
  const byPath = new Map<string, Wire.DiscussionDto[]>();
  for (const discussion of discussions) {
    const list = byPath.get(discussion.anchor.path);
    if (list) list.push(discussion);
    else byPath.set(discussion.anchor.path, [discussion]);
  }
  for (const list of byPath.values()) list.sort(byPlace);
  return byPath;
}

/**
 * Whether a discussion can be on `side` of a file with this status. A file the round added has no base lines
 * and one it deleted no head lines. A copy's base lines are its source's, a file of its own whose column keeps
 * them: the backend gives a copy no old name to follow (`renamed_from`), so what is attached to the source stays
 * with the source. The lines can still be picked there; they just hold no discussion.
 */
export const holdsSide = (status: Wire.FileChangeDto['status'], side: Side): boolean =>
  side === 'head' ? status !== 'deleted' : status !== 'added' && status !== 'copied';

/** What a reader is told on starting a discussion where `holdsSide` is false. */
export const NOT_THIS_FILES_LINES = {
  title: 'Those lines are of the file this was copied from',
  message: 'Comment on them in that file’s column, or pick lines of the new version.',
} as const;

/**
 * The review's discussions by the column that shows them, each column's in reading order. A discussion is on
 * a path and a side: the head's lines are of the file under the name it has, the base's of the file under the
 * name it had, so a renamed file's column holds both. A column holds only the sides `holdsSide` says it does. A
 * discussion whose file is not in the round (see `isFileGone`) is in no column.
 */
export function groupByColumn(
  columns: ReadonlyArray<Pick<Wire.FileChangeDto, 'path' | 'oldPath' | 'status'>>,
  discussions: readonly Wire.DiscussionDto[],
): Map<string, Wire.DiscussionDto[]> {
  const byPath = groupByPath(discussions.filter((discussion) => !isFileGone(discussion)));
  const byColumn = new Map<string, Wire.DiscussionDto[]>();
  for (const file of columns) {
    const head = holdsSide(file.status, 'head')
      ? (byPath.get(file.path) ?? []).filter((discussion) => discussion.anchor.side === 'head')
      : [];
    const base = holdsSide(file.status, 'base')
      ? (byPath.get(anchorPath(file, 'base')) ?? []).filter((discussion) => discussion.anchor.side === 'base')
      : [];
    if (head.length + base.length > 0) byColumn.set(file.path, [...head, ...base].sort(byPlace));
  }
  return byColumn;
}

/** A column's discussions: those still on their lines, and the outdated ones, which sit in a band at its top. */
export function splitOutdated(discussions: readonly Wire.DiscussionDto[]): {
  anchored: Wire.DiscussionDto[];
  outdated: Wire.DiscussionDto[];
} {
  return {
    anchored: discussions.filter((discussion) => !isOutdated(discussion)),
    outdated: discussions.filter(isOutdated),
  };
}

/** One stop of `n` and `p`. */
export interface DiscussionStop {
  id: string;
  path: string;
  outdated: boolean;
}

/**
 * The discussions in the order `n` and `p` walk them: column by column in the
 * strip's order, each column's outdated ones (at its top) and then the others
 * by their lines. What "Hide resolved" hides is not walked to.
 */
export function discussionOrder(
  paths: readonly string[],
  byPath: ReadonlyMap<string, readonly Wire.DiscussionDto[]>,
  hideResolved: boolean,
): DiscussionStop[] {
  return paths.flatMap((path) => {
    const { anchored, outdated } = splitOutdated(visibleDiscussions(byPath.get(path) ?? [], hideResolved));
    return [
      ...outdated.map((discussion) => ({ id: discussion.id, path, outdated: true })),
      ...anchored.map((discussion) => ({ id: discussion.id, path, outdated: false })),
    ];
  });
}

/**
 * The stop `direction` steps from the focused discussion, wrapping round the
 * ends. With none focused (or one that is not in the walk) the first stop at
 * or after the current column is the next, and the last at or before it the
 * previous. `null` when there is nowhere to go.
 */
export function neighbour(
  order: readonly DiscussionStop[],
  currentId: string | null,
  direction: 1 | -1,
  currentPath: string | null,
  paths: readonly string[],
): DiscussionStop | null {
  if (order.length === 0) return null;
  const at = currentId === null ? -1 : order.findIndex((stop) => stop.id === currentId);
  if (at >= 0) return order[(at + direction + order.length) % order.length] ?? null;
  const column = currentPath === null ? -1 : paths.indexOf(currentPath);
  if (column < 0) return (direction === 1 ? order[0] : order[order.length - 1]) ?? null;
  const inColumn = (stop: DiscussionStop) => paths.indexOf(stop.path);
  if (direction === 1) return order.find((stop) => inColumn(stop) >= column) ?? order[0] ?? null;
  return [...order].reverse().find((stop) => inColumn(stop) <= column) ?? order[order.length - 1] ?? null;
}
