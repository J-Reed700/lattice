import { describe, expect, it } from 'vitest';

import { fromEditorText, lineFeeds, sameText, toEditorText } from '../editText';

describe('line endings', () => {
  it('turns carriage returns and line feeds into line feeds, and leaves a lone carriage return', () => {
    expect(lineFeeds('a\r\nb\r\n')).toBe('a\nb\n');
    expect(lineFeeds('a\rb')).toBe('a\rb');
  });

  it('reads two versions as the same when they differ only in line ending or a leading byte order mark', () => {
    expect(sameText('a\r\nb\r\n', 'a\nb\n')).toBe(true);
    expect(sameText('﻿a\n', 'a\n')).toBe(true);
    expect(sameText('a\nb\n', 'a\nB\n')).toBe(false);
    expect(sameText('a\n', 'a')).toBe(false);
  });
});

describe('text going into the editor', () => {
  it('is the text as it is, with line feeds, when only one version is shown', () => {
    expect(toEditorText('a\r\nb', false)).toEqual({ doc: 'a\nb', bare: false });
  });

  it('gets the line break a merge view draws on a last line that has none, and remembers it is not the file’s', () => {
    expect(toEditorText('a\nb', true)).toEqual({ doc: 'a\nb\n', bare: true });
    expect(toEditorText('a\nb\n', true)).toEqual({ doc: 'a\nb\n', bare: false });
    expect(toEditorText('', true)).toEqual({ doc: '', bare: false });
  });

  it('drops a byte order mark, which the editor never shows', () => {
    expect(toEditorText('﻿a\n', true).doc).toBe('a\n');
  });
});

describe('text coming back from the editor', () => {
  it('takes the drawn line break off again, so a file with no last line break is saved without one', () => {
    expect(fromEditorText('a\nb\n', true)).toBe('a\nb');
    expect(fromEditorText('a\nbc\n', true)).toBe('a\nbc');
  });

  it('keeps a line break the reader typed after the last line', () => {
    expect(fromEditorText('a\nb\n\n', true)).toBe('a\nb\n');
  });

  it('keeps a text the editor holds without the drawn line break, which the reader took out', () => {
    expect(fromEditorText('a\nb', true)).toBe('a\nb');
  });

  it('gives back exactly what it is given when nothing was drawn', () => {
    expect(fromEditorText('a\nb\n', false)).toBe('a\nb\n');
    const original = 'one\ntwo';
    expect(fromEditorText(toEditorText(original, true).doc, true)).toBe(original);
  });
});
