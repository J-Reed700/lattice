import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { flushPendingEdit, registerEditFlush, registerUnsavedWork, useExplorerStore as store } from '../explorerStore';

const ROOT = '/work/app';
const root = { root: ROOT, name: 'app' };
const range = { startLine: 3, endLine: 7 };

// The file view says what is unsaved and how to ask the person; the store only uses what it was told.
const h = { dirty: new Set<string>(), confirm: vi.fn() };

/** Lets what the person's answer starts run. */
const settled = () => new Promise((resolve) => setTimeout(resolve, 0));

let unregister: () => void = () => undefined;
afterEach(() => unregister());

beforeEach(() => {
  localStorage.clear();
  h.dirty.clear();
  h.confirm.mockReset();
  h.confirm.mockResolvedValue(true);
  unregister = registerUnsavedWork({
    paths: (folder) => (folder === ROOT ? [...h.dirty] : []),
    confirm: h.confirm,
  });
  store.setState({ root, expanded: new Set(), openPath: 'src/a.rs', back: [], forward: [], selection: null, highlight: null, aliases: {}, editing: false });
});

describe('Edit mode in the session', () => {
  it('is off to begin with, and on until it is turned off', () => {
    expect(store.getState().editing).toBe(false);

    store.getState().setEditing(true);
    store.getState().openFile('src/b.rs');

    expect(store.getState()).toMatchObject({ editing: true, openPath: 'src/b.rs' });
    store.getState().setEditing(false);
    expect(store.getState().editing).toBe(false);
  });

  it('goes off with the folder, whose files are not the next one\'s', () => {
    store.getState().setEditing(true);

    store.getState().setRoot({ root: '/work/other', name: 'other' });

    expect(store.getState()).toMatchObject({ editing: false, openPath: null });
  });
});

describe('leaving a file with unsaved edits', () => {
  it('goes at once when no file view has said where unsaved work is', () => {
    unregister();
    h.dirty.add('src/a.rs');

    store.getState().openFile('src/b.rs');

    expect(store.getState().openPath).toBe('src/b.rs');
    expect(h.confirm).not.toHaveBeenCalled();
  });

  it('goes at once when the file is clean', () => {
    store.getState().openFile('src/b.rs');

    expect(store.getState().openPath).toBe('src/b.rs');
    expect(h.confirm).not.toHaveBeenCalled();
  });

  it('asks first when opening another file, and opens it once the person says to go on', async () => {
    h.dirty.add('src/a.rs');

    store.getState().openFile('src/b.rs');

    expect(h.confirm).toHaveBeenCalledWith(ROOT, ['src/a.rs']);
    expect(store.getState().openPath).toBe('src/a.rs');
    await settled();
    expect(store.getState()).toMatchObject({ openPath: 'src/b.rs', back: ['src/a.rs'] });
  });

  it('stays when the person does', async () => {
    h.dirty.add('src/a.rs');
    h.confirm.mockResolvedValue(false);

    store.getState().openFile('src/b.rs');
    await settled();

    expect(store.getState()).toMatchObject({ openPath: 'src/a.rs', back: [] });
  });

  it('asks about the open file only, not another file\'s work', () => {
    h.dirty.add('src/other.rs');

    store.getState().openFile('src/b.rs');

    expect(store.getState().openPath).toBe('src/b.rs');
    expect(h.confirm).not.toHaveBeenCalled();
  });

  it('does not ask for the file that is already open', () => {
    h.dirty.add('src/a.rs');

    store.getState().openFile('src/a.rs');
    store.getState().showFile('src/a.rs');
    store.getState().reveal('src/a.rs', range);

    expect(h.confirm).not.toHaveBeenCalled();
    expect(store.getState().highlight).toMatchObject({ path: 'src/a.rs', range });
  });

  it.each<[string, () => void, Record<string, unknown>]>([
    ['showFile', () => store.getState().showFile('src/b.rs'), { openPath: 'src/b.rs' }],
    ['reveal', () => store.getState().reveal('src/b.rs', range), { openPath: 'src/b.rs', highlight: { path: 'src/b.rs', range } }],
  ])('asks before %s opens another file', async (_name, open, after) => {
    h.dirty.add('src/a.rs');

    open();
    expect(h.confirm).toHaveBeenCalledWith(ROOT, ['src/a.rs']);
    expect(store.getState().openPath).toBe('src/a.rs');
    await settled();

    expect(store.getState()).toMatchObject(after);
  });

  it('asks before Back and Forward', async () => {
    store.setState({ back: ['src/z.rs'], forward: [] });
    h.dirty.add('src/a.rs');

    store.getState().goBack();
    expect(store.getState().openPath).toBe('src/a.rs');
    await settled();
    expect(store.getState()).toMatchObject({ openPath: 'src/z.rs', forward: ['src/a.rs'] });

    h.confirm.mockResolvedValue(false);
    h.dirty.clear();
    h.dirty.add('src/z.rs');
    store.getState().goForward();
    await settled();
    expect(store.getState()).toMatchObject({ openPath: 'src/z.rs', forward: ['src/a.rs'] });
    expect(h.confirm).toHaveBeenCalledTimes(2);
  });

  it('does not ask for Back where there is nowhere to go', () => {
    h.dirty.add('src/a.rs');

    store.getState().goBack();
    store.getState().goForward();

    expect(h.confirm).not.toHaveBeenCalled();
  });

  it('asks before the folder changes, and changes it once the person says to go on', async () => {
    h.dirty.add('src/a.rs');

    store.getState().setRoot(null);
    expect(h.confirm).toHaveBeenCalledWith(ROOT, ['src/a.rs']);
    expect(store.getState().root).toEqual(root);
    await settled();

    expect(store.getState()).toMatchObject({ root: null, openPath: null });
  });

  it('asks about every file of the folder when it changes, not only the open one', async () => {
    h.dirty.add('src/other.rs');
    h.dirty.add('src/a.rs');

    store.getState().setRoot(null);
    expect(h.confirm).toHaveBeenCalledWith(ROOT, ['src/other.rs', 'src/a.rs']);
    await settled();

    expect(store.getState().root).toBeNull();
  });
});

describe('switching the folder', () => {
  const other = { root: '/work/other', name: 'other' };

  it('resolves once the folder is the open one, after the person has gone on', async () => {
    h.dirty.add('src/a.rs');
    let answer!: (proceed: boolean) => void;
    h.confirm.mockReturnValue(new Promise<boolean>((resolve) => { answer = resolve; }));

    const switched = store.getState().switchRoot(other);
    expect(store.getState().root).toEqual(root);
    answer(true);

    await expect(switched).resolves.toBe(true);
    expect(store.getState().root).toEqual(other);
    expect(h.confirm).toHaveBeenCalledTimes(1);
  });

  it('resolves false, and keeps the folder, when the person chooses to stay', async () => {
    h.dirty.add('src/a.rs');
    h.confirm.mockResolvedValue(false);

    await expect(store.getState().switchRoot(other)).resolves.toBe(false);

    expect(store.getState()).toMatchObject({ root, openPath: 'src/a.rs' });
  });

  it('resolves at once for a folder that is open already, and for one with nothing unsaved', async () => {
    h.dirty.add('src/a.rs');
    await expect(store.getState().switchRoot(root)).resolves.toBe(true);
    expect(h.confirm).not.toHaveBeenCalled();

    h.dirty.clear();
    await expect(store.getState().switchRoot(other)).resolves.toBe(true);
    expect(store.getState().root).toEqual(other);
    expect(h.confirm).not.toHaveBeenCalled();
  });

  it('discards stale confirm outcomes when a newer navigation supersedes an earlier one', async () => {
    h.dirty.add('src/a.rs');
    let resolveFirst!: (proceed: boolean) => void;
    let resolveSecond!: (proceed: boolean) => void;
    h.confirm
      .mockReturnValueOnce(new Promise<boolean>((resolve) => { resolveFirst = resolve; }))
      .mockReturnValueOnce(new Promise<boolean>((resolve) => { resolveSecond = resolve; }));

    store.getState().openFile('src/first.rs');
    store.getState().openFile('src/second.rs');

    resolveSecond(true);
    await settled();
    expect(store.getState().openPath).toBe('src/second.rs');

    resolveFirst(true);
    await settled();
    expect(store.getState().openPath).toBe('src/second.rs');
  });

  it('handles confirm rejections gracefully without overwriting state', async () => {
    h.dirty.add('src/a.rs');
    h.confirm.mockRejectedValueOnce(new Error('dialog closed'));

    await expect(store.getState().switchRoot(other)).resolves.toBe(false);
    expect(store.getState()).toMatchObject({ root, openPath: 'src/a.rs' });
  });
});

describe('the editor\'s unreported text', () => {
  it('is handed over before asking, so what was just typed counts', () => {
    const flush = vi.fn(() => h.dirty.add('src/a.rs'));
    const unregister = registerEditFlush(flush);

    store.getState().openFile('src/b.rs');

    expect(flush).toHaveBeenCalled();
    expect(h.confirm).toHaveBeenCalledWith(ROOT, ['src/a.rs']);
    unregister();
  });

  it('can be asked for on its own, and forgotten', () => {
    const flush = vi.fn();
    const unregister = registerEditFlush(flush);

    flushPendingEdit();
    expect(flush).toHaveBeenCalledTimes(1);

    unregister();
    flushPendingEdit();
    expect(flush).toHaveBeenCalledTimes(1);
  });

  it('is not forgotten by an older editor leaving after a newer one arrived', () => {
    const older = vi.fn();
    const newer = vi.fn();
    const unregisterOlder = registerEditFlush(older);
    const unregisterNewer = registerEditFlush(newer);

    unregisterOlder();
    flushPendingEdit();

    expect(newer).toHaveBeenCalledTimes(1);
    unregisterNewer();
  });
});
