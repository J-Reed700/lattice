import { describe, expect, it } from 'vitest';

import type { RevisionTargetDto } from '@/lib/bindings';
import { cites, filePiece, reply, said } from '@/tests/replyFixtures';

import {
  drawReply,
  extendReply,
  fileMarkFor,
  findReplyMarks,
  markFor,
  markIndex,
  markReply,
  plainTextOf,
  QUOTE_END,
  QUOTE_START,
  replyOf,
  replyPlainText,
  revisionFromAttribute,
  withoutMarks,
  writtenOf,
  type ReplyPiece,
} from '../replyPieces';

describe('reply pieces', () => {
  it('reads an index back from its mark', () => {
    for (const index of [0, 7, 10, 305]) {
      const captured = markFor(index).slice(1, -1);
      expect(markIndex(captured)).toBe(index);
    }
  });

  it('takes a message without pieces as one piece of text', () => {
    expect(replyOf({ content: 'Plain words.' })).toEqual([said('Plain words.')]);
    expect(replyOf({ content: '' })).toEqual([]);
    expect(replyOf({ content: 'ignored', reply: reply('Kept ', 2, '.') })).toEqual(reply('Kept ', 2, '.'));
  });

  it('joins streamed text and keeps each reference on its own', () => {
    const grown = extendReply(reply('Kale ', 3), reply(' grows', 4, ' fast'));

    expect(grown).toEqual(reply('Kale ', 3, ' grows', 4, ' fast'));
    expect(extendReply(reply('One '), [said('two')])).toEqual([said('One two')]);
    expect(grown.map(writtenOf).join('')).toBe('Kale [s3] grows[s4] fast');
  });

  it('draws a source reference as a mark and the number it shows', () => {
    const drawn = drawReply(reply('Kale grows ', 3, ' and chard ', 5, '.'));

    expect(drawn.numbers).toEqual([3, 5]);
    expect(drawn.markdown).toBe(`Kale grows ${markFor(0)} and chard ${markFor(1)}.`);
    expect(drawn.readable).toBe('Kale grows [3] and chard [5].');
  });

  it('draws a file reference as inline code with the lines it names', () => {
    const drawn = drawReply([said('See '), filePiece(2, 'grid.rs', 4, 9), said(' and '), filePiece(3, 'a.rs', 7, 7), said('.')]);

    expect(drawn.numbers).toEqual([]);
    expect(drawn.files).toEqual([]);
    expect(drawn.markdown).toBe('See `grid.rs:4-9` and `a.rs:7`.');
    expect(plainTextOf({ content: '', reply: [filePiece(2, 'grid.rs', 4, 9)] })).toBe('grid.rs:4-9');
  });

  it('gives a folder reply file marks that read as the same text', () => {
    const drawn = drawReply([said('See '), filePiece(2, 'grid.rs', 4, 9), said('.')], true);

    expect(drawn.files).toEqual([{ name: 'grid.rs', lines: { first: 4, last: 9 } }]);
    expect(drawn.markdown).toBe(`See \`${fileMarkFor(0)}grid.rs:4-9\`.`);
    expect(drawn.readable).toBe('See `grid.rs:4-9`.');
  });

  it('leaves bracketed digits in text alone', () => {
    const drawn = drawReply(reply('Step [3] is plain ', 1, '.'));

    expect(drawn.numbers).toEqual([1]);
    expect(drawn.readable).toBe('Step [3] is plain [1].');
  });

  it('finds the marks of a drawn reply with the number each stands for', () => {
    const drawn = drawReply(reply('Kale ', 3, ' and chard ', 5, '.'));

    expect(findReplyMarks(drawn.markdown, drawn.numbers).map((mark) => mark.number)).toEqual([3, 5]);
    expect(findReplyMarks('Step [3] is plain.', drawn.numbers)).toEqual([]);
    expect(findReplyMarks(drawn.markdown, [])).toEqual([]);
  });

  it('writes a reply as plain text with its source references left out', () => {
    expect(replyPlainText(reply('Kale grows fast ', 3, '. Chard ', 5, ' bolts', 4, ', then dies.'))).toBe(
      'Kale grows fast. Chard bolts, then dies.',
    );
    expect(plainTextOf({ content: 'Spaced  out , as typed.' })).toBe('Spaced  out , as typed.');
    expect(plainTextOf({ content: 'stored [s3]', reply: reply('shown ', 3) })).toBe('shown ');
  });

  describe('a quotation', () => {
    const quoted = (text: string): ReplyPiece => ({ type: 'quoted', text });
    const speech = [said('The guide says '), quoted('Tea is hot.'), said(' Then '), cites(2), said('.')];

    it('is written between its own marks, which withoutMarks takes out again', () => {
      const { raw, numbers } = markReply(speech);

      expect(raw).toBe(`The guide says ${QUOTE_START}Tea is hot.${QUOTE_END} Then ${markFor(0)}.`);
      expect(numbers).toEqual([2]);
      expect(withoutMarks(raw)).toBe('The guide says Tea is hot. Then .');
    });

    it('uses private-use characters after the reference marks', () => {
      expect(QUOTE_START).toBe('\uE00E');
      expect(QUOTE_END).toBe('\uE00F');
    });

    it('is written in curly quotes where the message keeps its own text', () => {
      expect(writtenOf(quoted('Tea is hot.'))).toBe('“Tea is hot.”');
      expect(speech.map(writtenOf).join('')).toBe('The guide says “Tea is hot.” Then [s2].');
    });

    it('keeps its curly quotes in plain text, copy and export', () => {
      expect(replyPlainText(speech)).toBe('The guide says “Tea is hot.” Then.');
      expect(drawReply(speech).readable).toBe('The guide says “Tea is hot.” Then [2].');
    });
  });
});

describe('a reference in a review\'s thread', () => {
  const target: RevisionTargetDto = { at: 'inSnapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' };
  const revisionPiece = (revision: RevisionTargetDto): ReplyPiece => ({
    type: 'reference',
    reference: { written: '[r1:11-12]', kind: 'revision', number: 1, name: 'src/a.rs', lines: { first: 11, last: 12 }, revision },
  });

  it('is drawn as a file reference that remembers which version it points at', () => {
    const drawn = drawReply([said('See '), revisionPiece(target), said('.')], true);
    expect(drawn.markdown).toBe(`See \`${fileMarkFor(0)}src/a.rs:11-12\`.`);
    expect(drawn.readable).toBe('See `src/a.rs:11-12`.');
    expect(drawn.files).toEqual([{ name: 'src/a.rs', lines: { first: 11, last: 12 }, revision: target }]);
  });

  it('reads as the file and its lines in plain text', () => {
    expect(replyPlainText([revisionPiece(target)])).toBe('src/a.rs:11-12');
  });

  it('leaves a plain file reference with no version', () => {
    const drawn = drawReply([filePiece(1, 'src/a.rs', 3, 4)], true);
    expect(drawn.files[0]).not.toHaveProperty('revision');
  });
});

describe('a version a chip carries', () => {
  it('is read back from its attribute, in either shape', () => {
    const inRound: RevisionTargetDto = { at: 'inSnapshot', snapshotId: 's1', side: 'head', path: 'src/a.rs' };
    const atCommit: RevisionTargetDto = { at: 'atCommit', commit: 'd4e5f6a', path: 'src/a.rs' };
    expect(revisionFromAttribute(JSON.stringify(inRound))).toEqual(inRound);
    expect(revisionFromAttribute(JSON.stringify(atCommit))).toEqual(atCommit);
  });

  it('is nothing for an attribute that is missing, is not JSON or is not a version', () => {
    expect(revisionFromAttribute(undefined)).toBeNull();
    expect(revisionFromAttribute('')).toBeNull();
    expect(revisionFromAttribute('not json')).toBeNull();
    expect(revisionFromAttribute('null')).toBeNull();
    expect(revisionFromAttribute('"src/a.rs"')).toBeNull();
    expect(revisionFromAttribute(JSON.stringify({ at: 'elsewhere', path: 'a.rs' }))).toBeNull();
    expect(revisionFromAttribute(JSON.stringify({ at: 'inSnapshot', snapshotId: 's1', side: 'middle', path: 'a.rs' }))).toBeNull();
    expect(revisionFromAttribute(JSON.stringify({ at: 'inSnapshot', side: 'head', path: 'a.rs' }))).toBeNull();
    expect(revisionFromAttribute(JSON.stringify({ at: 'atCommit', commit: 7, path: 'a.rs' }))).toBeNull();
  });

  it('keeps only the fields of its shape', () => {
    expect(revisionFromAttribute(JSON.stringify({ at: 'atCommit', commit: 'abc', path: 'a.rs', extra: true }))).toEqual({
      at: 'atCommit',
      commit: 'abc',
      path: 'a.rs',
    });
  });
});
