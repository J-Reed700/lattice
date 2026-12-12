import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import {
  anchorProblem,
  describeAnchor,
  endLine,
  linesOf,
  locateAnchor,
  MAX_ANCHOR_BYTES,
  MAX_ANCHOR_LINES,
  toCodeTangent,
  toWireAnchor,
  type CodeAnchor,
} from '../anchor';

const anchor: CodeAnchor = {
  root: '/work/app',
  path: 'src/app.rs',
  startLine: 40,
  lineCount: 3,
  revision: null,
  excerpt: 'fn main() {\n    run();\n}\n',
  surface: 'explorer',
};

const dto = (overrides: Partial<Wire.ConversationTangentDto> = {}): Wire.ConversationTangentDto => ({
  conversationId: 't1',
  parentConversationId: 'p1',
  sourceConversationId: 'p1',
  sourceMessageId: null,
  selectedText: anchor.excerpt,
  title: 'app.rs · lines 40–42',
  createdAt: '2026-12-12T10:00:00.000Z',
  updatedAt: '2026-12-12T10:05:00.000Z',
  contextMessageCount: 1,
  replyCount: 2,
  code: { ...anchor, reviewId: null },
  ...overrides,
});

describe('endLine and describeAnchor', () => {
  it('end on the last line of the range', () => {
    expect(endLine(anchor)).toBe(42);
    expect(endLine({ startLine: 7, lineCount: 1 })).toBe(7);
    expect(endLine({ startLine: 7, lineCount: 0 })).toBe(7);
  });

  it('name the lines and the file', () => {
    expect(describeAnchor(anchor)).toBe('lines 40–42 of src/app.rs');
    expect(describeAnchor({ ...anchor, lineCount: 1 })).toBe('line 40 of src/app.rs');
  });
});

describe('anchorProblem', () => {
  it('accepts a range the backend will take', () => {
    expect(anchorProblem(anchor)).toBeNull();
    expect(anchorProblem({ ...anchor, lineCount: MAX_ANCHOR_LINES })).toBeNull();
  });

  it('says why a range is too long or blank', () => {
    expect(anchorProblem({ ...anchor, lineCount: MAX_ANCHOR_LINES + 1 })).toBe('Select 500 lines or fewer for a tangent.');
    expect(anchorProblem({ ...anchor, excerpt: ' \n\t' })).toBe('The selected lines are blank.');
    // The limit is the backend's, which counts bytes.
    expect(anchorProblem({ ...anchor, excerpt: 'x'.repeat(MAX_ANCHOR_BYTES) })).toBeNull();
    expect(anchorProblem({ ...anchor, excerpt: 'é'.repeat(MAX_ANCHOR_BYTES / 2 + 1) })).toBe(
      'The selected lines are too long for a tangent. Select a smaller part of the file.',
    );
  });
});

describe('toWireAnchor', () => {
  it('sends a missing review as none', () => {
    expect(toWireAnchor(anchor)).toEqual({ ...anchor, reviewId: null });
    expect(toWireAnchor({ ...anchor, surface: 'review', reviewId: 'r1', revision: 'abc1234' })).toMatchObject({
      surface: 'review',
      reviewId: 'r1',
      revision: 'abc1234',
    });
  });
});

describe('toCodeTangent', () => {
  it('maps a tangent on code, with its time as milliseconds', () => {
    expect(toCodeTangent(dto())).toEqual({
      id: 't1',
      parentId: 'p1',
      anchor: { ...anchor, reviewId: null },
      title: 'app.rs · lines 40–42',
      updatedAt: Date.parse('2026-12-12T10:05:00.000Z'),
      replies: 2,
      inherited: 1,
    });
  });

  it('is nothing for a tangent of a reply, which is about no code', () => {
    expect(toCodeTangent(dto({ code: null, sourceMessageId: 'm1' }))).toBeNull();
  });

  it('takes a time it cannot read as zero', () => {
    expect(toCodeTangent(dto({ updatedAt: '' }))?.updatedAt).toBe(0);
  });
});

describe('locateAnchor', () => {
  const file = linesOf('one\ntwo\nthree\nfour\nthree\nfour\nfive\n');

  it('keeps lines that still read where they were asked', () => {
    expect(locateAnchor(file, { startLine: 3, excerpt: 'three\nfour\n' })).toEqual({ startLine: 3, moved: false });
  });

  it('finds the same lines where they went, the nearest place when there are several', () => {
    expect(locateAnchor(file, { startLine: 6, excerpt: 'three\nfour' })).toEqual({ startLine: 5, moved: true });
    expect(locateAnchor(file, { startLine: 1, excerpt: 'three\nfour' })).toEqual({ startLine: 3, moved: true });
  });

  it('is nothing when the lines are gone, or only part of them is', () => {
    expect(locateAnchor(file, { startLine: 2, excerpt: 'two\nthree\nnine' })).toBeNull();
    expect(locateAnchor(file, { startLine: 2, excerpt: 'missing' })).toBeNull();
  });

  it('does not run off the end of the file', () => {
    expect(locateAnchor(file, { startLine: 99, excerpt: 'five' })).toEqual({ startLine: 7, moved: true });
    expect(locateAnchor([], { startLine: 1, excerpt: 'one' })).toBeNull();
  });

  it('takes the lines whatever break the quotation used', () => {
    expect(locateAnchor(file, { startLine: 2, excerpt: 'two\r\nthree\r\n' })).toEqual({ startLine: 2, moved: false });
  });
});
