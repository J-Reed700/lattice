import { describe, expect, it } from 'vitest';

import { replaceLines } from '../replaceLines';

const FILE = ['fn main() {', '    run();', '    done();', '}', ''].join('\n');

describe('replaceLines', () => {
  it('replaces the lines when they still read what was expected', () => {
    expect(replaceLines(FILE, 2, 2, '    run();\n    done();', '    go();')).toBe('fn main() {\n    go();\n}\n');
  });

  it('replaces one line with several, and several with one', () => {
    expect(replaceLines(FILE, 2, 1, '    run();', '    a();\n    b();')).toBe('fn main() {\n    a();\n    b();\n    done();\n}\n');
    expect(replaceLines('a\nb\nc\n', 1, 3, 'a\nb\nc', 'z')).toBe('z\n');
  });

  it('says the lines moved when they no longer read as expected', () => {
    expect(replaceLines(FILE, 2, 1, '    walk();', 'x')).toBeNull();
    // A line past the end, or before the start, is not there.
    expect(replaceLines(FILE, 5, 3, 'a', 'x')).toBeNull();
    expect(replaceLines(FILE, 0, 1, 'fn main() {', 'x')).toBeNull();
    expect(replaceLines(FILE, 2, -1, '', 'x')).toBeNull();
    expect(replaceLines(FILE, Number.NaN, 1, 'x', 'x')).toBeNull();
  });

  it('compares by lines: a final line break on either block does not matter', () => {
    expect(replaceLines(FILE, 2, 1, '    run();\n', '    go();\n')).toBe('fn main() {\n    go();\n    done();\n}\n');
    expect(replaceLines(FILE, 2, 1, '    run();', '    go();\n')).toBe('fn main() {\n    go();\n    done();\n}\n');
  });

  it('keeps an empty line a line, and removes lines for an empty replacement', () => {
    expect(replaceLines('a\nb\nc\n', 2, 1, 'b', '\n')).toBe('a\n\nc\n');
    expect(replaceLines('a\nb\nc\n', 2, 1, 'b', '')).toBe('a\nc\n');
  });

  it('keeps the file\'s own line endings', () => {
    expect(replaceLines('a\r\nb\r\nc\r\n', 2, 1, 'b', 'x\ny')).toBe('a\r\nx\r\ny\r\nc\r\n');
    // The expected block may use the other ending: the lines are what is compared.
    expect(replaceLines('a\r\nb\r\n', 1, 2, 'a\nb', 'z')).toBe('z\r\n');
  });

  it('keeps a file without a last line break without one', () => {
    expect(replaceLines('a\nb', 2, 1, 'b', 'c\nd')).toBe('a\nc\nd');
    expect(replaceLines('a\nb', 1, 1, 'a', 'x')).toBe('a\nb'.replace('a', 'x'));
  });

  it('inserts before a line when it replaces none of them', () => {
    expect(replaceLines('a\nc\n', 2, 0, '', 'b')).toBe('a\nb\nc\n');
    // After the last line, which had no break to end it.
    expect(replaceLines('a\nb', 3, 0, '', 'c')).toBe('a\nb\nc');
  });

  it('refuses to replace lines that are not the ones expected when none are meant', () => {
    expect(replaceLines('a\nc\n', 2, 0, 'c', 'b')).toBeNull();
  });

  it('works on a file of one line and on an empty one', () => {
    expect(replaceLines('only', 1, 1, 'only', 'other')).toBe('other');
    expect(replaceLines('', 1, 0, '', 'x')).toBe('x\n');
  });
});
