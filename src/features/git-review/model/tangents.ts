/**
 * Code tangents as the columns read them (design §12.12): which side of the
 * round a tangent's lines are on, whether they are still where it was asked,
 * and what the gutter and the folded line say of it. A tangent names the
 * version of the file it was asked on by a commit (or by `null`, the files on
 * disk), not by a round, so it follows the code and not the review. Pure.
 */

import type { CodeTangent, CodeTangentSummary } from '@/features/code-tangents';
import type * as Wire from '@/lib/bindings';

import { anchorPath, lastLineOf, textLines, type NoteInfo, type Side } from './anchors';
import { plural } from './format';

/** What a round's two sides are, for matching a tangent's revision. */
export type RoundRevisions = Pick<Wire.SnapshotDto, 'headKind' | 'headCommit' | 'baseCommit'>;

/**
 * The revision a tangent asked about `side` is recorded with: the base's
 * commit, a commit head's commit, and `null` for a head that is the files on
 * disk (the staged files are the closest thing to them a tangent can read).
 * `null` for the base of a round that has none: there are no lines to ask about.
 */
export function revisionFor(side: Side, round: RoundRevisions): string | null {
  if (side === 'base') return round.baseCommit;
  return round.headKind === 'commit' ? round.headCommit : null;
}

/** The side of the round a revision is, or `null` when it is neither (a tangent about some other version). */
export function tangentSide(revision: string | null, round: RoundRevisions): Side | null {
  if (round.headKind === 'commit' ? revision === round.headCommit && revision !== null : revision === null) return 'head';
  return revision !== null && revision === round.baseCommit ? 'base' : null;
}

/**
 * Whether lines of the files on disk are still the ones a tangent was asked
 * about: the file moves under a tangent that is not tied to a commit. The
 * words are compared without their spacing, and one that starts the other
 * counts (the excerpt a tangent keeps may have been cut short).
 */
export function stillOnTheLines(excerpt: string, current: readonly string[]): boolean {
  const squash = (text: string) =>
    text
      .replace(/\r/g, '')
      .split('\n')
      .map((line) => line.trim())
      .filter((line) => line !== '')
      .join('\n');
  const asked = squash(excerpt);
  const now = squash(current.join('\n'));
  if (asked === '') return true;
  // Lines that are gone or blank now are not the ones asked about.
  return now !== '' && (now.startsWith(asked) || asked.startsWith(now));
}

/** A tangent of one file, placed in the round: the side its lines are on. */
export interface PlacedTangent {
  tangent: CodeTangent;
  side: Side;
}

/**
 * The tangents of a file that belong in this round's columns: those asked about
 * the round's base or head, and, where the head is the files on disk, only
 * those whose lines are still what they were asked about.
 */
export function tangentsInRound(
  tangents: readonly CodeTangent[],
  round: RoundRevisions,
  texts: { base: string | null; head: string | null },
): PlacedTangent[] {
  const placed: PlacedTangent[] = [];
  for (const tangent of tangents) {
    const side = tangentSide(tangent.anchor.revision, round);
    if (side === null) continue;
    const { startLine, lineCount, excerpt } = tangent.anchor;
    const text = side === 'base' ? texts.base : texts.head;
    // A commit's lines never move. The files on disk do, and the text may not be read yet (then it is not doubted).
    if (side === 'head' && round.headKind !== 'commit' && text !== null) {
      const lines = textLines(text).slice(startLine - 1, startLine - 1 + Math.max(1, lineCount));
      if (!stillOnTheLines(excerpt, lines)) continue;
    }
    placed.push({ tangent, side });
  }
  return placed.sort((a, b) => a.tangent.anchor.startLine - b.tangent.anchor.startLine || a.tangent.updatedAt - b.tangent.updatedAt);
}

/**
 * The tangents a file's column draws, from those read for each of its names:
 * the ones on its new version's lines are under its name, and the ones on its
 * old version's under the name it had there, which is another for a renamed
 * file. A tangent of either name on the other side is about a file that is not
 * this one.
 */
export function fileTangents(
  file: { oldPath: string | null },
  read: { path: readonly CodeTangent[]; oldPath: readonly CodeTangent[] },
  round: RoundRevisions,
  texts: { base: string | null; head: string | null },
): PlacedTangent[] {
  if (file.oldPath === null) return tangentsInRound(read.path, round, texts);
  const underOldName = new Set(read.oldPath.map((tangent) => tangent.id));
  return tangentsInRound([...read.path, ...read.oldPath], round, texts).filter(
    ({ tangent, side }) => underOldName.has(tangent.id) === (side === 'base'),
  );
}

/** How many tangents of one name belong in the round, by the side of it they are on. */
export type SideCounts = Readonly<Record<Side, number>>;

/**
 * How many tangents each name has that belong in the round, by side, for the
 * list of files and the map, from the backend's counts by file and version. A
 * version the round has neither as base nor as head does not count; with no
 * round, every one does, as the head's. The counts cannot tell whether the
 * lines of a tangent on the files on disk have since moved, which a column,
 * with the text in hand, can.
 */
export function tangentCounts(
  summaries: readonly CodeTangentSummary[],
  round: RoundRevisions | undefined,
): ReadonlyMap<string, SideCounts> {
  const counts = new Map<string, Record<Side, number>>();
  for (const { path, revision, count } of summaries) {
    const side = round ? tangentSide(revision, round) : 'head';
    if (side === null) continue;
    const held = counts.get(path) ?? { base: 0, head: 0 };
    held[side] += count;
    counts.set(path, held);
  }
  return counts;
}

/**
 * How many tangents a file's tile shows: those on its new version's lines,
 * under its name, and those on its old version's, under the name it had
 * there, as its column draws them (`fileTangents`).
 */
export function tangentCountOf(counts: ReadonlyMap<string, SideCounts>, file: { path: string; oldPath: string | null }): number {
  return (counts.get(file.path)?.head ?? 0) + (counts.get(anchorPath(file, 'base'))?.base ?? 0);
}

/** The last line a tangent is about. */
export const lastTangentLine = (tangent: CodeTangent): number =>
  lastLineOf({ startLine: tangent.anchor.startLine, lineCount: tangent.anchor.lineCount });

/** What hovering a tangent's marker shows: its title and how far the conversation has gone. */
export function tangentPreview(tangent: CodeTangent): string {
  return tangent.replies > 0 ? `${tangent.title} · ${plural(tangent.replies, 'reply', 'replies')}` : tangent.title;
}

/** What the gutter marker and the folded line say of a tangent. */
export function tangentNote(tangent: CodeTangent, folded: boolean): NoteInfo {
  return {
    tone: 'tangent',
    count: Math.max(1, tangent.replies),
    folded,
    label: `Tangent, ${tangentPreview(tangent)}. ${folded ? 'Press to show it.' : 'Press to fold it.'}`,
    preview: tangentPreview(tangent),
  };
}
