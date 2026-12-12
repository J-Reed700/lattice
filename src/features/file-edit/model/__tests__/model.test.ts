import { describe, expect, it } from 'vitest';

import { whyNotEditable } from '../editability';
import { fileNameOf, toEditorText } from '../lineText';
import { isEditable } from '../types';

const text = { binary: false, tooLarge: false, text: 'x', fingerprint: 'a'.repeat(64) };

describe('whyNotEditable', () => {
  it('is null for a file read whole as text, which has a fingerprint', () => {
    expect(whyNotEditable(text)).toBeNull();
    expect(whyNotEditable({ ...text, text: '' })).toBeNull();
  });

  it('says why not, in words, for each kind of file that cannot be', () => {
    expect(whyNotEditable({ ...text, binary: true, text: null, fingerprint: null })).toBe("Binary files can't be edited.");
    expect(whyNotEditable({ ...text, tooLarge: true, text: null, fingerprint: null })).toBe('This file is too large to edit.');
    expect(whyNotEditable({ ...text, text: null, fingerprint: null })).toBe("This file's text couldn't be read.");
    expect(whyNotEditable({ ...text, fingerprint: null })).toMatch(/isn't plain UTF-8 text/);
    expect(whyNotEditable({ ...text, fingerprint: undefined })).toMatch(/isn't plain UTF-8 text/);
  });
});

describe('toEditorText', () => {
  it('breaks lines as CodeMirror does: CRLF, a lone CR and LF are all one break', () => {
    expect(toEditorText('a\r\nb\rc\nd')).toBe('a\nb\nc\nd');
    expect(toEditorText('a\n\r\nb')).toBe('a\n\nb');
    expect(toEditorText('no breaks')).toBe('no breaks');
  });
});

describe('fileNameOf', () => {
  it('is the last part of the path', () => {
    expect(fileNameOf('src/deep/main.rs')).toBe('main.rs');
    expect(fileNameOf('main.rs')).toBe('main.rs');
    expect(fileNameOf('src/')).toBe('src/');
  });
});

describe('isEditable', () => {
  it('tells a version from a reason', () => {
    expect(isEditable({ root: '/r', path: 'a', text: '', fingerprint: 'f' })).toBe(true);
    expect(isEditable({ reason: 'binary' })).toBe(false);
    expect(isEditable(undefined)).toBe(false);
  });
});
