/**
 * What the `changesToCm` and `DiffView` tests share: a line diff that reports
 * the way the backend does, and the lines a merge view's chunks cover in the
 * backend's terms, so the two can be compared.
 */

import { Text } from '@codemirror/state';

import type * as Wire from '@/lib/bindings';

import type { Chunk } from '@codemirror/merge';

export interface Spans {
  old: Wire.LineSpanDto;
  new: Wire.LineSpanDto;
}

/** A text's lines by the backend's rule: a line ends at `\n`, and a final `\n` starts no line. */
export function backendLines(text: string): string[] {
  if (text === '') return [];
  const body = text.endsWith('\n') ? text.slice(0, -1) : text;
  return body.split('\n');
}

/** The document a merge view builds from a text. */
export const docOf = (text: string): Text => Text.of(text.split('\n'));

/**
 * The line diff of two texts as the backend would report it: blocks of changed
 * lines separated by lines both texts have, found by a longest common
 * subsequence. No inline edits.
 */
export function lineDiff(oldText: string, newText: string): Wire.TextDiffDto {
  const a = backendLines(oldText);
  const b = backendLines(newText);
  const common: number[][] = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  for (let i = a.length - 1; i >= 0; i -= 1) {
    for (let j = b.length - 1; j >= 0; j -= 1) {
      common[i]![j] = a[i] === b[j] ? common[i + 1]![j + 1]! + 1 : Math.max(common[i + 1]![j]!, common[i]![j + 1]!);
    }
  }

  const changes: Wire.LineChangeDto[] = [];
  let open: { oldAt: number; newAt: number; removed: number; added: number } | null = null;
  const close = () => {
    if (!open) return;
    changes.push({
      old: { start: open.oldAt, count: open.removed },
      new: { start: open.newAt, count: open.added },
      inline: [],
    });
    open = null;
  };
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    if (i < a.length && j < b.length && a[i] === b[j]) {
      close();
      i += 1;
      j += 1;
      continue;
    }
    open ??= { oldAt: i + 1, newAt: j + 1, removed: 0, added: 0 };
    if (j >= b.length || (i < a.length && common[i + 1]![j]! >= common[i]![j + 1]!)) {
      open.removed += 1;
      i += 1;
    } else {
      open.added += 1;
      j += 1;
    }
  }
  close();
  return {
    changes,
    added: changes.reduce((sum, change) => sum + change.new.count, 0),
    removed: changes.reduce((sum, change) => sum + change.old.count, 0),
    whitespaceOnly: false,
  };
}

/** The backend's blocks, as spans. */
export const blockSpans = (diff: Wire.TextDiffDto): Spans[] => diff.changes.map(({ old, new: added }) => ({ old, new: added }));

/**
 * Where a chunk's side falls, as the backend reports a block: the first line
 * and how many lines. A chunk's end may point one past the document (a last
 * line without a terminator); an empty side is the line it sits before.
 */
function sideSpan(doc: Text, from: number, to: number): Wire.LineSpanDto {
  const start = doc.lineAt(from).number;
  if (to <= from) return { start, count: 0 };
  const end = to > doc.length ? doc.lines + 1 : doc.lineAt(to).number;
  return { start, count: end - start };
}

/** What lines each chunk covers, in the backend's terms. */
export function chunkSpans(chunks: readonly Chunk[], a: Text, b: Text): Spans[] {
  return chunks.map((chunk) => ({
    old: sideSpan(a, chunk.fromA, chunk.toA),
    new: sideSpan(b, chunk.fromB, chunk.toB),
  }));
}

/**
 * Whether the unchanged lines between the chunks are as many on both sides:
 * what the merge view relies on to keep the two texts level. A text that does
 * not end in a line break has no empty last line to count, so the last gap is
 * left out when the two texts differ in that.
 */
export function levelBetween(spans: readonly Spans[], oldLines: number, newLines: number, includeTail: boolean): boolean {
  let oldNext = 1;
  let newNext = 1;
  for (const span of spans) {
    if (span.old.start - oldNext !== span.new.start - newNext) return false;
    oldNext = span.old.start + span.old.count;
    newNext = span.new.start + span.new.count;
  }
  return !includeTail || oldLines + 1 - oldNext === newLines + 1 - newNext;
}
