/**
 * Pure word/token-level editorial redline builder over a file's base/head text
 * and backend `TextDiffDto`.
 *
 * Preserves exact 1-based `baseLine` and `headLine` numbers matching the
 * backend's `textLines` convention so clicking or Shift+clicking rows creates
 * real `LineSelection` anchors for discussions and chat focus.
 */

import type * as Wire from '@/lib/bindings';

import { textLines, type Side } from './anchors';

export type RedlineRunKind = 'equal' | 'insert' | 'delete';

export interface RedlineRun {
  kind: RedlineRunKind;
  text: string;
}

export type RedlineRowKind = 'unchanged' | 'changed' | 'added' | 'deleted';

export interface RedlineRow {
  /** Stable key for React rendering. */
  key: string;
  kind: RedlineRowKind;
  /** 1-based line number in base (old), or `null` for pure additions. */
  baseLine: number | null;
  /** 1-based line number in head (new), or `null` for pure deletions. */
  headLine: number | null;
  /** Side used when anchoring a LineSelection on this row (`head` if present, else `base`). */
  anchorSide: Side;
  /** 1-based line number on `anchorSide`. */
  anchorLine: number;
  /** Word/token-level inline diff runs for this row. */
  runs: RedlineRun[];
  /** True when the visible text contains only whitespace (paragraph break). */
  blank: boolean;
}

/**
 * Memory guard for the O(m*n) exact LCS table (200,000 Uint32 cells ≈ 800 KB).
 * Lines whose trimmed inner token counts exceed this area switch cleanly to
 * linear-memory unique-token anchor diffing rather than allocating an unbounded
 * matrix or truncating text.
 */
const MAX_LCS_CELLS = 200_000;

/** Tokenize text into words, punctuation/symbols, and whitespace runs. */
export function tokenizeProse(text: string): string[] {
  if (text === '') return [];
  const matches = text.match(/\s+|[^\s\p{P}\p{S}]+|[\p{P}\p{S}]/gu);
  return matches ?? [text];
}

function mergeRuns(runs: readonly RedlineRun[]): RedlineRun[] {
  const merged: RedlineRun[] = [];
  for (const run of runs) {
    if (run.text === '') continue;
    const prev = merged[merged.length - 1];
    if (prev?.kind === run.kind) {
      prev.text += run.text;
    } else {
      merged.push({ kind: run.kind, text: run.text });
    }
  }
  return merged;
}

/** Exact LCS diff over small/medium token slices (`m * n <= MAX_LCS_CELLS`). */
function diffTokensLcs(oldTokens: readonly string[], newTokens: readonly string[]): RedlineRun[] {
  const m = oldTokens.length;
  const n = newTokens.length;
  const cols = n + 1;
  const dp = new Uint32Array((m + 1) * cols);

  for (let i = m - 1; i >= 0; i -= 1) {
    const rowOffset = i * cols;
    const nextRowOffset = (i + 1) * cols;
    const oldToken = oldTokens[i];
    for (let j = n - 1; j >= 0; j -= 1) {
      if (oldToken === newTokens[j]) {
        dp[rowOffset + j] = dp[nextRowOffset + j + 1] + 1;
      } else {
        const down = dp[nextRowOffset + j];
        const right = dp[rowOffset + j + 1];
        dp[rowOffset + j] = down >= right ? down : right;
      }
    }
  }

  const runs: RedlineRun[] = [];
  let i = 0;
  let j = 0;
  while (i < m && j < n) {
    if (oldTokens[i] === newTokens[j]) {
      runs.push({ kind: 'equal', text: oldTokens[i] });
      i += 1;
      j += 1;
    } else if (dp[(i + 1) * cols + j] >= dp[i * cols + j + 1]) {
      runs.push({ kind: 'delete', text: oldTokens[i] });
      i += 1;
    } else {
      runs.push({ kind: 'insert', text: newTokens[j] });
      j += 1;
    }
  }
  while (i < m) {
    runs.push({ kind: 'delete', text: oldTokens[i] });
    i += 1;
  }
  while (j < n) {
    runs.push({ kind: 'insert', text: newTokens[j] });
    j += 1;
  }
  return runs;
}

/**
 * Linear-memory Patience-style anchor diff for very long single-line paragraphs.
 * Finds unique matching tokens (non-whitespace words), takes their longest
 * increasing subsequence as anchors, and recursively diffs the smaller gaps.
 */
function diffTokensAnchored(oldTokens: readonly string[], newTokens: readonly string[]): RedlineRun[] {
  const oldCounts = new Map<string, number>();
  const oldIndex = new Map<string, number>();
  for (let i = 0; i < oldTokens.length; i += 1) {
    const tok = oldTokens[i];
    if (tok.trim() === '') continue;
    oldCounts.set(tok, (oldCounts.get(tok) ?? 0) + 1);
    oldIndex.set(tok, i);
  }

  const newCounts = new Map<string, number>();
  for (let j = 0; j < newTokens.length; j += 1) {
    const tok = newTokens[j];
    if (tok.trim() === '') continue;
    newCounts.set(tok, (newCounts.get(tok) ?? 0) + 1);
  }

  // Unique anchors in newTokens order, storing [oldIdx, newIdx].
  const pairs: Array<[number, number]> = [];
  for (let j = 0; j < newTokens.length; j += 1) {
    const tok = newTokens[j];
    if (oldCounts.get(tok) === 1 && newCounts.get(tok) === 1) {
      const idx = oldIndex.get(tok);
      if (idx !== undefined) pairs.push([idx, j]);
    }
  }

  if (pairs.length === 0) {
    return [
      { kind: 'delete', text: oldTokens.join('') },
      { kind: 'insert', text: newTokens.join('') },
    ];
  }

  // Longest increasing subsequence on oldIdx (O(k log k)).
  const tails: number[] = [];
  const tailPairIdx: number[] = [];
  const prevPairIdx = new Int32Array(pairs.length).fill(-1);

  for (let p = 0; p < pairs.length; p += 1) {
    const val = pairs[p][0];
    let lo = 0;
    let hi = tails.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (tails[mid] < val) lo = mid + 1;
      else hi = mid;
    }
    tails[lo] = val;
    tailPairIdx[lo] = p;
    if (lo > 0) prevPairIdx[p] = tailPairIdx[lo - 1];
  }

  const anchors: Array<[number, number]> = [];
  let cursor = tailPairIdx[tailPairIdx.length - 1] ?? -1;
  while (cursor !== -1) {
    anchors.push(pairs[cursor]);
    cursor = prevPairIdx[cursor];
  }
  anchors.reverse();

  const runs: RedlineRun[] = [];
  let oi = 0;
  let nj = 0;
  for (const [ao, an] of anchors) {
    if (ao > oi || an > nj) {
      runs.push(...diffTokenSlices(oldTokens.slice(oi, ao), newTokens.slice(nj, an)));
    }
    runs.push({ kind: 'equal', text: oldTokens[ao] });
    oi = ao + 1;
    nj = an + 1;
  }
  if (oi < oldTokens.length || nj < newTokens.length) {
    runs.push(...diffTokenSlices(oldTokens.slice(oi), newTokens.slice(nj)));
  }
  return runs;
}

function diffTokenSlices(oldTokens: readonly string[], newTokens: readonly string[]): RedlineRun[] {
  if (oldTokens.length === 0) {
    return newTokens.length === 0 ? [] : [{ kind: 'insert', text: newTokens.join('') }];
  }
  if (newTokens.length === 0) {
    return [{ kind: 'delete', text: oldTokens.join('') }];
  }

  // Trim identical prefix & suffix tokens in O(min(m, n)).
  let start = 0;
  const minLen = Math.min(oldTokens.length, newTokens.length);
  while (start < minLen && oldTokens[start] === newTokens[start]) start += 1;

  let oldEnd = oldTokens.length;
  let newEnd = newTokens.length;
  while (oldEnd > start && newEnd > start && oldTokens[oldEnd - 1] === newTokens[newEnd - 1]) {
    oldEnd -= 1;
    newEnd -= 1;
  }

  const prefix: RedlineRun[] = start > 0 ? [{ kind: 'equal', text: oldTokens.slice(0, start).join('') }] : [];
  const suffix: RedlineRun[] = oldEnd < oldTokens.length ? [{ kind: 'equal', text: oldTokens.slice(oldEnd).join('') }] : [];

  const innerOld = oldTokens.slice(start, oldEnd);
  const innerNew = newTokens.slice(start, newEnd);

  let middle: RedlineRun[];
  if (innerOld.length === 0 && innerNew.length === 0) {
    middle = [];
  } else if (innerOld.length === 0) {
    middle = [{ kind: 'insert', text: innerNew.join('') }];
  } else if (innerNew.length === 0) {
    middle = [{ kind: 'delete', text: innerOld.join('') }];
  } else if (innerOld.length * innerNew.length <= MAX_LCS_CELLS) {
    middle = diffTokensLcs(innerOld, innerNew);
  } else {
    middle = diffTokensAnchored(innerOld, innerNew);
  }

  return [...prefix, ...middle, ...suffix];
}

/** Compute word/token-level inline diff runs between two line strings. */
export function diffWords(oldText: string, newText: string): RedlineRun[] {
  if (oldText === newText) {
    return oldText === '' ? [] : [{ kind: 'equal', text: oldText }];
  }
  if (oldText === '') return [{ kind: 'insert', text: newText }];
  if (newText === '') return [{ kind: 'delete', text: oldText }];
  return mergeRuns(diffTokenSlices(tokenizeProse(oldText), tokenizeProse(newText)));
}

const isBlankRuns = (runs: readonly RedlineRun[]): boolean => runs.every((run) => run.text.trim() === '');

/**
 * Build editorial redline rows from a file's base text, head text, and backend
 * line-level diff. Every row carries exact 1-based `baseLine` / `headLine`
 * numbers matching backend anchors.
 */
export function buildProseRedline(
  base: string | null,
  head: string | null,
  diff: Wire.TextDiffDto,
): RedlineRow[] {
  const baseLines = textLines(base);
  const headLines = textLines(head);

  // Single-sided: added file (only head) or deleted file (only base).
  if (base === null && head !== null) {
    return headLines.map((line, index) => {
      const lineNo = index + 1;
      const runs: RedlineRun[] = line === '' ? [] : [{ kind: 'insert', text: line }];
      return {
        key: `add:${lineNo}`,
        kind: 'added',
        baseLine: null,
        headLine: lineNo,
        anchorSide: 'head',
        anchorLine: lineNo,
        runs,
        blank: line.trim() === '',
      };
    });
  }

  if (head === null && base !== null) {
    return baseLines.map((line, index) => {
      const lineNo = index + 1;
      const runs: RedlineRun[] = line === '' ? [] : [{ kind: 'delete', text: line }];
      return {
        key: `del:${lineNo}`,
        kind: 'deleted',
        baseLine: lineNo,
        headLine: null,
        anchorSide: 'base',
        anchorLine: lineNo,
        runs,
        blank: line.trim() === '',
      };
    });
  }

  const rows: RedlineRow[] = [];
  let baseCursor = 1;
  let headCursor = 1;

  const pushUnchanged = (untilBase: number, untilHead: number) => {
    while (baseCursor < untilBase && headCursor < untilHead) {
      const text = headLines[headCursor - 1] ?? '';
      rows.push({
        key: `eq:${baseCursor}:${headCursor}`,
        kind: 'unchanged',
        baseLine: baseCursor,
        headLine: headCursor,
        anchorSide: 'head',
        anchorLine: headCursor,
        runs: text === '' ? [] : [{ kind: 'equal', text }],
        blank: text.trim() === '',
      });
      baseCursor += 1;
      headCursor += 1;
    }
  };

  for (const change of diff.changes) {
    const oldStart = change.old.start;
    const oldCount = change.old.count;
    const newStart = change.new.start;
    const newCount = change.new.count;

    pushUnchanged(oldStart, newStart);

    const paired = Math.min(oldCount, newCount);
    for (let offset = 0; offset < paired; offset += 1) {
      const bLine = oldStart + offset;
      const hLine = newStart + offset;
      const oldText = baseLines[bLine - 1] ?? '';
      const newText = headLines[hLine - 1] ?? '';
      const runs = diffWords(oldText, newText);
      rows.push({
        key: `chg:${bLine}:${hLine}`,
        kind: oldText === newText ? 'unchanged' : 'changed',
        baseLine: bLine,
        headLine: hLine,
        anchorSide: 'head',
        anchorLine: hLine,
        runs,
        blank: isBlankRuns(runs),
      });
    }

    for (let offset = paired; offset < oldCount; offset += 1) {
      const bLine = oldStart + offset;
      const oldText = baseLines[bLine - 1] ?? '';
      const runs: RedlineRun[] = oldText === '' ? [] : [{ kind: 'delete', text: oldText }];
      rows.push({
        key: `del:${bLine}`,
        kind: 'deleted',
        baseLine: bLine,
        headLine: null,
        anchorSide: 'base',
        anchorLine: bLine,
        runs,
        blank: oldText.trim() === '',
      });
    }

    for (let offset = paired; offset < newCount; offset += 1) {
      const hLine = newStart + offset;
      const newText = headLines[hLine - 1] ?? '';
      const runs: RedlineRun[] = newText === '' ? [] : [{ kind: 'insert', text: newText }];
      rows.push({
        key: `add:${hLine}`,
        kind: 'added',
        baseLine: null,
        headLine: hLine,
        anchorSide: 'head',
        anchorLine: hLine,
        runs,
        blank: newText.trim() === '',
      });
    }

    baseCursor = Math.max(baseCursor, oldStart + oldCount);
    headCursor = Math.max(headCursor, newStart + newCount);
  }

  pushUnchanged(baseLines.length + 1, headLines.length + 1);

  return rows;
}
