import { describe, expect, it } from 'vitest';

import { applySuggestion, SUGGESTION_MOVED } from '../applySuggestion';

// The shared feature's own `replaceLines` is what does the replacing: this is how it is used.
const FILE = 'let a = 1;\nlet b = 2;\nlet c = 3;\n';
const lines = (startLine: number, lineCount: number, quoted: string[]) => ({ startLine, lineCount, quoted });

describe('replacing the lines a suggestion is on', () => {
  it('puts the suggestion in place of the lines, when they still read as the comment recorded them', () => {
    expect(applySuggestion(FILE, lines(2, 1, ['let b = 2;']), 'let b = 20;')).toBe('let a = 1;\nlet b = 20;\nlet c = 3;\n');
    expect(applySuggestion(FILE, lines(1, 2, ['let a = 1;', 'let b = 2;']), 'let ab = 3;')).toBe('let ab = 3;\nlet c = 3;\n');
  });

  it('can give more or fewer lines than it replaces', () => {
    expect(applySuggestion(FILE, lines(2, 1, ['let b = 2;']), 'let b = 2;\nlet b2 = 2;')).toBe('let a = 1;\nlet b = 2;\nlet b2 = 2;\nlet c = 3;\n');
  });

  it('reads a line that is empty as a line', () => {
    expect(applySuggestion('a\n\nc\n', lines(2, 1, ['']), 'b')).toBe('a\nb\nc\n');
  });

  it('says the lines moved, with no text, when they no longer read so', () => {
    expect(applySuggestion(FILE, lines(2, 1, ['let b = 9;']), 'x')).toBeNull();
    expect(applySuggestion(FILE, lines(3, 1, ['let b = 2;']), 'x')).toBeNull();
    expect(applySuggestion(FILE, lines(9, 1, ['let b = 2;']), 'x')).toBeNull();
  });

  it('keeps the file’s own line endings, which a save is given as they are', () => {
    expect(applySuggestion('a\r\nb\r\n', lines(2, 1, ['b']), 'B')).toBe('a\r\nB\r\n');
  });

  it('has words for when the lines moved', () => {
    expect(SUGGESTION_MOVED).toBe('These lines changed since the suggestion; refresh to re-anchor it.');
  });
});

describe('an empty suggestion, which asks for the lines to go', () => {
  it('takes them out without leaving an empty line where they were', () => {
    expect(applySuggestion(FILE, lines(2, 1, ['let b = 2;']), '')).toBe('let a = 1;\nlet c = 3;\n');
    expect(applySuggestion(FILE, lines(1, 2, ['let a = 1;', 'let b = 2;']), '')).toBe('let c = 3;\n');
  });

  it('keeps the file’s last line break, or the lack of one', () => {
    expect(applySuggestion('a\nb\nc', lines(2, 1, ['b']), '')).toBe('a\nc');
    expect(applySuggestion('a\nb\nc\n', lines(3, 1, ['c']), '')).toBe('a\nb\n');
  });

  it('leaves an empty file when every line goes', () => {
    expect(applySuggestion('a\n', lines(1, 1, ['a']), '')).toBe('');
  });

  it('is refused, like any other, when the lines moved', () => {
    expect(applySuggestion(FILE, lines(2, 1, ['let b = 9;']), '')).toBeNull();
    expect(applySuggestion(FILE, lines(3, 2, ['let c = 3;', '']), '')).toBeNull();
  });
});
