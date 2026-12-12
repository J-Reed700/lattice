import { beforeEach, describe, expect, it } from 'vitest';

import { bufferKey, dirtyPaths, dirtyPathsOf, useBufferStore } from '../bufferStore';

const ROOT = '/work/app';
const store = () => useBufferStore.getState();
const buffer = (path = 'a.rs', root = ROOT) => store().buffers[bufferKey(root, path)];
const version = (text: string, fingerprint = 'f1') => ({ text, fingerprint });

beforeEach(() => useBufferStore.setState({ buffers: {}, saving: {} }));

describe('starting', () => {
  it('begins a clean buffer from the disk version, in the editor\'s own line breaks', () => {
    store().start(ROOT, 'a.rs', version('one\r\ntwo\r\n'));

    expect(buffer()).toMatchObject({ root: ROOT, path: 'a.rs', baseFingerprint: 'f1', baseText: 'one\ntwo\n', draft: null, epoch: 0 });
  });

  it('keeps a draft against the version it was made from', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    store().change(ROOT, 'a.rs', 'one\ntwo\n');

    store().start(ROOT, 'a.rs', version('someone else\n', 'f2'));

    expect(buffer()).toMatchObject({ baseFingerprint: 'f1', baseText: 'one\n', draft: 'one\ntwo\n' });
  });

  it('takes a newer version when nothing was typed', () => {
    store().start(ROOT, 'a.rs', version('one\n'));

    store().start(ROOT, 'a.rs', version('newer\n', 'f2'));

    expect(buffer()).toMatchObject({ baseFingerprint: 'f2', baseText: 'newer\n', draft: null });
  });

  it('does not touch the state for the version it already has', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    const before = store().buffers;

    store().start(ROOT, 'a.rs', version('one\n'));

    expect(store().buffers).toBe(before);
  });

  it('keeps each file of each folder apart', () => {
    store().start(ROOT, 'a.rs', version('a\n'));
    store().start('/other', 'a.rs', version('other a\n'));
    store().change(ROOT, 'a.rs', 'changed\n');

    expect(buffer('a.rs', '/other')).toMatchObject({ baseText: 'other a\n', draft: null });
  });
});

describe('typing', () => {
  it('records the editor\'s text as the draft', () => {
    store().start(ROOT, 'a.rs', version('one\n'));

    store().change(ROOT, 'a.rs', 'one\ntwo\n');

    expect(buffer()?.draft).toBe('one\ntwo\n');
  });

  it('is not a draft once the text is the disk version\'s again', () => {
    store().start(ROOT, 'a.rs', version('one\r\n'));
    store().change(ROOT, 'a.rs', 'x\n');

    store().change(ROOT, 'a.rs', 'one\n');

    expect(buffer()?.draft).toBeNull();
    expect(dirtyPaths(ROOT)).toEqual([]);
  });

  it('takes the text in the editor\'s own line breaks, so a text with the file\'s own is no draft against its base', () => {
    store().start(ROOT, 'a.rs', version('one\r\ntwo\r\n'));

    store().change(ROOT, 'a.rs', 'one\r\ntwo\r\n');
    expect(buffer()?.draft).toBeNull();

    store().change(ROOT, 'a.rs', 'one\r\nthree\r\n');
    expect(buffer()?.draft).toBe('one\nthree\n');
  });

  it('an emptied file is a draft, not no draft', () => {
    store().start(ROOT, 'a.rs', version('one\n'));

    store().change(ROOT, 'a.rs', '');

    expect(buffer()?.draft).toBe('');
    expect(dirtyPaths(ROOT)).toEqual(['a.rs']);
  });

  it('does nothing for the same text again, or for a file not started', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    store().change(ROOT, 'a.rs', 'two\n');
    const before = store().buffers;

    store().change(ROOT, 'a.rs', 'two\n');
    store().change(ROOT, 'never-started.rs', 'x');

    expect(store().buffers).toBe(before);
  });
});

describe('discarding', () => {
  it('drops the draft and tells the editors to start again from the base', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    store().change(ROOT, 'a.rs', 'two\n');

    store().discard(ROOT, 'a.rs');

    expect(buffer()).toMatchObject({ draft: null, baseText: 'one\n', epoch: 1 });
  });

  it('leaves a clean buffer as it is', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    const before = store().buffers;

    store().discard(ROOT, 'a.rs');

    expect(store().buffers).toBe(before);
  });
});

describe('saving', () => {
  it('makes what was written the version to start from, and leaves nothing unsaved', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    store().change(ROOT, 'a.rs', 'two\n');

    store().saved(ROOT, 'a.rs', version('two\n', 'f2'));

    expect(buffer()).toMatchObject({ baseFingerprint: 'f2', baseText: 'two\n', draft: null, epoch: 0 });
  });

  it('keeps what was typed while the save ran', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    store().change(ROOT, 'a.rs', 'two\nthree\n');

    store().saved(ROOT, 'a.rs', version('two\n', 'f2'));

    expect(buffer()).toMatchObject({ baseFingerprint: 'f2', baseText: 'two\n', draft: 'two\nthree\n' });
  });

  it('keeps an emptied file the person has not saved', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    store().change(ROOT, 'a.rs', '');

    store().saved(ROOT, 'a.rs', version('one\n', 'f1'));

    expect(buffer()?.draft).toBe('');
  });
});

describe('adopting a version', () => {
  it('takes the text as the file and as what the editors show, and says so', () => {
    store().start(ROOT, 'a.rs', version('one\n'));
    store().change(ROOT, 'a.rs', 'mine\n');

    store().adopt(ROOT, 'a.rs', version('the disk\'s\r\n', 'f9'));

    expect(buffer()).toMatchObject({ baseFingerprint: 'f9', baseText: 'the disk\'s\n', draft: null, epoch: 1 });
    store().adopt(ROOT, 'a.rs', version('again\n', 'f10'));
    expect(buffer()?.epoch).toBe(2);
  });
});

describe('unsaved files', () => {
  it('are the drafts under a folder, in path order', () => {
    store().start(ROOT, 'b.rs', version('b\n'));
    store().start(ROOT, 'a.rs', version('a\n'));
    store().start(ROOT, 'clean.rs', version('c\n'));
    store().start('/other', 'z.rs', version('z\n'));
    store().change(ROOT, 'b.rs', 'B\n');
    store().change(ROOT, 'a.rs', 'A\n');
    store().change('/other', 'z.rs', 'Z\n');

    expect(dirtyPaths(ROOT)).toEqual(['a.rs', 'b.rs']);
    expect(dirtyPathsOf(store().buffers, '/other')).toEqual(['z.rs']);
    expect(dirtyPaths('/none')).toEqual([]);
  });
});

describe('what is kept', () => {
  it('puts away the oldest clean buffers past a limit, and never one with a draft', () => {
    store().start(ROOT, 'draft.rs', version('d\n'));
    store().change(ROOT, 'draft.rs', 'D\n');
    for (let index = 0; index < 80; index += 1) store().start(ROOT, `clean-${index}.rs`, version(`${index}\n`));

    const kept = Object.values(store().buffers);
    expect(kept.filter((one) => one.draft === null)).toHaveLength(64);
    expect(buffer('draft.rs')?.draft).toBe('D\n');
    expect(buffer('clean-0.rs')).toBeUndefined();
    expect(buffer('clean-79.rs')).toBeDefined();
  });
});

describe('the files being saved', () => {
  it('are marked while a save runs', () => {
    store().setSaving(ROOT, 'a.rs', true);
    expect(store().saving[bufferKey(ROOT, 'a.rs')]).toBe(true);
    const during = store().saving;

    store().setSaving(ROOT, 'a.rs', true);
    expect(store().saving).toBe(during);

    store().setSaving(ROOT, 'a.rs', false);
    expect(store().saving).toEqual({});
  });
});
