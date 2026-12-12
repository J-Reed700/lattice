import { describe, expect, it } from 'vitest';

import { describeLineRange, quotedLines, shortRevision } from '../codeRange';

describe('describeLineRange', () => {
  it('names one line and a run of lines', () => {
    expect(describeLineRange(40, 1)).toBe('line 40');
    expect(describeLineRange(40, 3)).toBe('lines 40–42');
  });

  it('takes no lines as the line it starts at', () => {
    expect(describeLineRange(5, 0)).toBe('line 5');
  });
});

describe('shortRevision', () => {
  it('is the first seven characters of a commit', () => {
    expect(shortRevision('3fa9c1d0e7b2a8c4')).toBe('3fa9c1d');
    expect(shortRevision('3fa9')).toBe('3fa9');
  });
});

describe('quotedLines', () => {
  it('drops the line break that ends the last line, and only that', () => {
    expect(quotedLines('a\nb\n')).toBe('a\nb');
    expect(quotedLines('a\r\nb\r\n')).toBe('a\r\nb');
    expect(quotedLines('a\n\nb')).toBe('a\n\nb');
  });
});
