import { describe, expect, it } from 'vitest';

import { buildProseRedline, diffWords, tokenizeProse } from '../proseDiff';

describe('tokenizeProse', () => {
  it('splits words, punctuation, and whitespace without losing any characters', () => {
    const sample = 'Hello, world!  Section 3.2 — revised.';
    expect(tokenizeProse(sample).join('')).toBe(sample);
    expect(tokenizeProse(sample)).toContain(',');
    expect(tokenizeProse(sample)).toContain('world');
  });

  it('handles empty text', () => {
    expect(tokenizeProse('')).toEqual([]);
  });
});

describe('diffWords', () => {
  it('highlights word-level replacements inside a sentence', () => {
    const runs = diffWords('The agreement terminates after 30 days.', 'The agreement renews after 90 days.');
    expect(runs).toEqual([
      { kind: 'equal', text: 'The agreement ' },
      { kind: 'delete', text: 'terminates' },
      { kind: 'insert', text: 'renews' },
      { kind: 'equal', text: ' after ' },
      { kind: 'delete', text: '30' },
      { kind: 'insert', text: '90' },
      { kind: 'equal', text: ' days.' },
    ]);
  });

  it('handles pure insertions, deletions, and identical lines', () => {
    expect(diffWords('', 'Added paragraph.')).toEqual([{ kind: 'insert', text: 'Added paragraph.' }]);
    expect(diffWords('Removed paragraph.', '')).toEqual([{ kind: 'delete', text: 'Removed paragraph.' }]);
    expect(diffWords('Unchanged.', 'Unchanged.')).toEqual([{ kind: 'equal', text: 'Unchanged.' }]);
    expect(diffWords('', '')).toEqual([]);
  });

  it('diffs very long single-line paragraphs cleanly without truncating', () => {
    const shared = Array.from({ length: 600 }, (_, i) => `word${i}`).join(' ');
    const oldText = `opening ${shared} legacyclause tail`;
    const newText = `revised ${shared} updatedclause tail`;
    const runs = diffWords(oldText, newText);
    const reconstructedOld = runs
      .filter((run) => run.kind !== 'insert')
      .map((run) => run.text)
      .join('');
    const reconstructedNew = runs
      .filter((run) => run.kind !== 'delete')
      .map((run) => run.text)
      .join('');
    expect(reconstructedOld).toBe(oldText);
    expect(reconstructedNew).toBe(newText);
    expect(runs.some((run) => run.kind === 'delete' && run.text.includes('legacyclause'))).toBe(true);
    expect(runs.some((run) => run.kind === 'insert' && run.text.includes('updatedclause'))).toBe(true);
  });
});

describe('buildProseRedline', () => {
  it('preserves exact 1-based base and head line numbers across unchanged, modified, added, and deleted lines', () => {
    const base = 'Intro paragraph.\n\nOld claim here.\nDropped note.\nConclusion.\n';
    const head = 'Intro paragraph.\n\nRevised claim here.\nConclusion.\nAdded appendix.\n';
    const diff = {
      changes: [
        { old: { start: 3, count: 2 }, new: { start: 3, count: 1 }, inline: [] },
        { old: { start: 6, count: 0 }, new: { start: 5, count: 1 }, inline: [] },
      ],
      added: 2,
      removed: 2,
      whitespaceOnly: false,
    };

    const rows = buildProseRedline(base, head, diff);
    expect(rows.map((row) => ({ kind: row.kind, base: row.baseLine, head: row.headLine, side: row.anchorSide, line: row.anchorLine }))).toEqual([
      { kind: 'unchanged', base: 1, head: 1, side: 'head', line: 1 },
      { kind: 'unchanged', base: 2, head: 2, side: 'head', line: 2 },
      { kind: 'changed', base: 3, head: 3, side: 'head', line: 3 },
      { kind: 'deleted', base: 4, head: null, side: 'base', line: 4 },
      { kind: 'unchanged', base: 5, head: 4, side: 'head', line: 4 },
      { kind: 'added', base: null, head: 5, side: 'head', line: 5 },
    ]);

    expect(rows[1].blank).toBe(true);
    expect(rows[2].runs).toEqual([
      { kind: 'delete', text: 'Old' },
      { kind: 'insert', text: 'Revised' },
      { kind: 'equal', text: ' claim here.' },
    ]);
  });

  it('handles added-only and deleted-only files', () => {
    const emptyDiff = { changes: [], added: 2, removed: 0, whitespaceOnly: false };
    const added = buildProseRedline(null, 'Line one\nLine two\n', emptyDiff);
    expect(added).toHaveLength(2);
    expect(added[0]).toMatchObject({ kind: 'added', baseLine: null, headLine: 1, anchorSide: 'head', anchorLine: 1 });

    const deleted = buildProseRedline('Gone one\n', null, { changes: [], added: 0, removed: 1, whitespaceOnly: false });
    expect(deleted).toHaveLength(1);
    expect(deleted[0]).toMatchObject({ kind: 'deleted', baseLine: 1, headLine: null, anchorSide: 'base', anchorLine: 1 });
  });
});
