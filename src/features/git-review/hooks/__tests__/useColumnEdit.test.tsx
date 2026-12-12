import { act, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { adoptedBuffer, bufferOf, fileEdit, fileOnDisk, fileRefused, resetFileEdit, typedInto, writtenOnDisk } from '../../__tests__/fileEditMock';
import { ROOT } from '../../__tests__/fixtures';
import { flushColumnEdits, useEditViewStore } from '../../stores/editViewStore';
import { useColumnEdit, type ColumnEditInput } from '../useColumnEdit';

vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

const PATH = 'src/a.rs';
const initialEdit = useEditViewStore.getInitialState();

const input = (over: Partial<ColumnEditInput> = {}): ColumnEditInput => ({
  root: ROOT,
  path: PATH,
  editing: true,
  loaded: true,
  blocked: null,
  headText: 'one\n',
  ...over,
});

const mount = (over: Partial<ColumnEditInput> = {}) =>
  renderHook((props: ColumnEditInput) => useColumnEdit(props), { initialProps: input(over) });

/** Lets a save that was started run to its end, and what follows it in the hook. */
const settle = () =>
  act(async () => {
    await new Promise<void>((resolve) => setTimeout(resolve, 0));
  });

beforeEach(() => {
  resetFileEdit();
  useEditViewStore.setState(initialEdit, true);
  fileOnDisk(ROOT, PATH, 'one\n');
});

afterEach(() => {
  vi.useRealTimers();
});

describe('whether the column can be typed in', () => {
  it('can, once the page is in Edit mode and the file has been read', () => {
    const { result } = mount();
    expect(result.current.edit).not.toBeNull();
    expect(result.current.edit?.text()).toBe('one\n');
    expect(result.current.reason).toBeNull();
  });

  it('cannot while the page is only reviewing, and the file is not read for it', () => {
    const { result } = mount({ editing: false });
    expect(result.current.edit).toBeNull();
    expect(result.current.reason).toBeNull();
    expect(bufferOf(ROOT, PATH)).toBeUndefined();
  });

  it('cannot before the round’s version of the file is known', () => {
    const { result } = mount({ loaded: false });
    expect(result.current.edit).toBeNull();
  });

  it('cannot when the round says the file is not text, and says why', () => {
    const { result } = mount({ blocked: 'Binary files are not edited here' });
    expect(result.current.edit).toBeNull();
    expect(result.current.reason).toBe('Binary files are not edited here');
  });

  it('cannot when reading it for editing is refused, and says why', () => {
    fileRefused(ROOT, PATH, 'This file is too large to edit');
    const { result } = mount();
    expect(result.current.edit).toBeNull();
    expect(result.current.reason).toBe('This file is too large to edit');
  });

  it('cannot without a folder to save to', () => {
    const { result } = mount({ root: null });
    expect(result.current.edit).toBeNull();
  });

  it('starts the buffer from the file as read, once', () => {
    const { rerender } = mount();
    expect(bufferOf(ROOT, PATH)).toMatchObject({ baseFingerprint: 'fp-0', baseText: 'one\n', draft: null });
    act(() => typedInto(ROOT, PATH, 'typed\n'));
    rerender(input());
    // The draft is the reader's; reading the same version again does not begin over.
    expect(bufferOf(ROOT, PATH)?.draft).toBe('typed\n');
  });
});

describe('what is typed', () => {
  it('goes to the buffer once typing pauses, and is the editor’s text until then', () => {
    vi.useFakeTimers();
    const { result } = mount();
    act(() => result.current.edit?.onChange('one\ntwo\n'));
    expect(result.current.edit?.text()).toBe('one\ntwo\n');
    expect(bufferOf(ROOT, PATH)?.draft).toBeNull();
    act(() => {
      vi.advanceTimersByTime(250);
    });
    expect(bufferOf(ROOT, PATH)?.draft).toBe('one\ntwo\n');
    expect(result.current.dirty).toBe(true);
  });

  it('goes to the buffer as it is the last time, when the column leaves the strip', () => {
    vi.useFakeTimers();
    const { result, unmount } = mount();
    act(() => result.current.edit?.onChange('one\nlast\n'));
    unmount();
    expect(bufferOf(ROOT, PATH)?.draft).toBe('one\nlast\n');
  });

  it('goes to the buffer when the page asks the columns for it, without waiting for typing to pause', () => {
    vi.useFakeTimers();
    const { result } = mount();
    act(() => result.current.edit?.onChange('one\nasked for\n'));
    expect(bufferOf(ROOT, PATH)?.draft).toBeNull();
    act(() => flushColumnEdits());
    expect(bufferOf(ROOT, PATH)?.draft).toBe('one\nasked for\n');
  });

  it('goes to the buffer, and is asked about, when Edit ends before typing paused', () => {
    vi.useFakeTimers();
    const { result, rerender } = mount();
    act(() => result.current.edit?.onChange('one\nlast words\n'));
    rerender(input({ editing: false }));
    expect(bufferOf(ROOT, PATH)?.draft).toBe('one\nlast words\n');
    expect(result.current.dirty).toBe(true);
    // Nothing is left to be written a beat later.
    act(() => {
      vi.advanceTimersByTime(250);
    });
    expect(bufferOf(ROOT, PATH)?.draft).toBe('one\nlast words\n');
  });

  it('is not typed in until the buffer is on the file just read, so it never starts from what an earlier session left', () => {
    // An earlier session's clean buffer, and the disk has moved on since.
    adoptedBuffer(ROOT, PATH, 'old\n', 'fp-old');
    fileOnDisk(ROOT, PATH, 'one\n');
    const seen: Array<string | null> = [];
    const { result } = renderHook(
      (props: ColumnEditInput) => {
        const column = useColumnEdit(props);
        seen.push(column.edit ? column.edit.text() : null);
        return column;
      },
      { initialProps: input() },
    );
    expect(result.current.edit?.text()).toBe('one\n');
    expect(seen).not.toContain('old\n');
  });

  it('is what the editor starts from when the column comes back, from the buffer', () => {
    const first = mount();
    first.unmount();
    act(() => typedInto(ROOT, PATH, 'draft\n'));
    const { result } = mount();
    expect(result.current.edit?.text()).toBe('draft\n');
  });

  it('says the buffer holds unsaved text', () => {
    const { result } = mount();
    expect(result.current.dirty).toBe(false);
    act(() => typedInto(ROOT, PATH, 'typed\n'));
    expect(result.current.dirty).toBe(true);
  });
});

describe('saving', () => {
  it('saves the text it is given, and says the file was saved, and reads it again', async () => {
    const { result } = mount();
    act(() => result.current.edit?.onSave('one\nsaved\n'));
    await settle();
    expect(fileEdit.saves).toEqual([{ root: ROOT, path: PATH, text: 'one\nsaved\n' }]);
    expect(useEditViewStore.getState().saved).toEqual([PATH]);
    expect(fileEdit.refetch).toHaveBeenCalled();
    expect(result.current.dirty).toBe(false);
  });

  it('saves what the editor holds from the column’s own button', async () => {
    const { result } = mount();
    act(() => result.current.edit?.onChange('one\ntyped\n'));
    act(() => result.current.save());
    await settle();
    expect(fileEdit.saves.map((saved) => saved.text)).toEqual(['one\ntyped\n']);
  });

  it('says nothing was saved when the reader cancels, and keeps what is typed', async () => {
    fileEdit.saveAnswer = { kind: 'cancelled' };
    const { result } = mount();
    act(() => result.current.edit?.onChange('one\ntyped\n'));
    act(() => result.current.edit?.onSave('one\ntyped\n'));
    await settle();
    expect(useEditViewStore.getState().saved).toEqual([]);
    expect(result.current.edit?.text()).toBe('one\ntyped\n');
    expect(result.current.edit?.revision).toBe(0);
  });

  it('builds the editor again from the disk’s text when the reader took the disk’s version instead', async () => {
    const { result } = mount();
    act(() => result.current.edit?.onChange('one\ntyped\n'));
    expect(result.current.edit?.revision).toBe(0);
    fileEdit.saveAnswer = (root, path) => {
      // The dialog's "Use the disk version" takes the disk's text as the file.
      adoptedBuffer(root, path, 'one\ndisk\n', 'fp-5');
      return { kind: 'cancelled' };
    };
    act(() => result.current.edit?.onSave('one\ntyped\n'));
    await settle();
    expect(result.current.edit?.revision).toBe(1);
    expect(result.current.edit?.text()).toBe('one\ndisk\n');
    expect(useEditViewStore.getState().saved).toEqual([]);
  });

  it('builds the editor again from what the dialog saved, when that is not what the editor held', async () => {
    const { result } = mount();
    act(() => result.current.edit?.onChange('one\nmine\n'));
    fileEdit.saveAnswer = (root, path) => {
      // "Compare" lets the reader change their side before "Save this".
      adoptedBuffer(root, path, 'one\nmerged\n', 'fp-9');
      return { kind: 'saved', fingerprint: 'fp-9' };
    };
    act(() => result.current.edit?.onSave('one\nmine\n'));
    await settle();
    expect(result.current.edit?.revision).toBe(1);
    expect(result.current.edit?.text()).toBe('one\nmerged\n');
    expect(useEditViewStore.getState().saved).toEqual([PATH]);
  });

  it('starts the next Edit from the file as it is then, not from what was typed in the one before', async () => {
    const { result, rerender } = mount();
    act(() => result.current.edit?.onSave('v2\n'));
    await settle();
    expect(bufferOf(ROOT, PATH)).toMatchObject({ baseText: 'v2\n', draft: null });
    rerender(input({ editing: false }));
    // A suggestion applied while the page only reviews writes the file, without an editor to tell.
    act(() => writtenOnDisk(ROOT, PATH, 'v3\n', 'fp-9'));
    rerender(input({ editing: true }));
    expect(result.current.edit?.text()).toBe('v3\n');
    expect(result.current.dirty).toBe(false);
  });

  it('does not bring back what it typed once the file was written another way, when the column leaves', async () => {
    const { result, rerender, unmount } = mount();
    act(() => result.current.edit?.onSave('v2\n'));
    await settle();
    rerender(input({ editing: false }));
    act(() => writtenOnDisk(ROOT, PATH, 'v3\n', 'fp-9'));
    unmount();
    expect(bufferOf(ROOT, PATH)).toMatchObject({ baseText: 'v3\n', draft: null });
  });

  it('does not write text typed before the editor was replaced into the buffer it was replaced in', async () => {
    vi.useFakeTimers();
    const { result } = mount();
    act(() => result.current.edit?.onChange('one\nlate\n'));
    act(() => adoptedBuffer(ROOT, PATH, 'one\ndisk\n', 'fp-5'));
    act(() => {
      vi.advanceTimersByTime(250);
    });
    expect(bufferOf(ROOT, PATH)?.draft).toBeNull();
    expect(result.current.edit?.text()).toBe('one\ndisk\n');
  });
});

describe('a file the disk has moved on from', () => {
  it('is said to have moved when the disk’s text is not the round’s, and the page is told', () => {
    const { result } = mount({ headText: 'old\n' });
    expect(result.current.moved).toBe(true);
    expect(useEditViewStore.getState().moved).toEqual([PATH]);
  });

  it('has not moved when only the line ending or a byte order mark differs', () => {
    const { result } = mount({ headText: '﻿one\r\n' });
    expect(result.current.moved).toBe(false);
    expect(useEditViewStore.getState().moved).toEqual([]);
  });

  it('has not moved after the reader saved it here, which is no surprise', () => {
    const { result, rerender } = mount({ headText: 'old\n' });
    expect(result.current.moved).toBe(true);
    act(() => useEditViewStore.getState().noteSaved(PATH));
    rerender(input({ headText: 'old\n' }));
    expect(result.current.moved).toBe(false);
    expect(useEditViewStore.getState().moved).toEqual([]);
  });

  it('is forgotten when the column leaves', () => {
    const { unmount } = mount({ headText: 'old\n' });
    unmount();
    expect(useEditViewStore.getState().moved).toEqual([]);
  });
});
