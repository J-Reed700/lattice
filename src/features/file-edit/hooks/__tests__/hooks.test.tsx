import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';

import { useBufferStore } from '../../stores/bufferStore';
import { useDialogStore } from '../../stores/dialogStore';
import { useDirtyPaths, useFileBuffer } from '../useFileBuffer';
import { confirmLeaving, useUnsavedGuard } from '../useUnsavedGuard';

const ROOT = '/work/app';
const version = (text: string, fingerprint = 'f1', path = 'a.rs') => ({ root: ROOT, path, text, fingerprint });

beforeEach(() => {
  useBufferStore.setState({ buffers: {}, saving: {} });
  useDialogStore.setState({ requests: [] });
});

describe('useFileBuffer', () => {
  it('has nothing before editing starts', () => {
    const { result } = renderHook(() => useFileBuffer(ROOT, 'a.rs'));

    expect(result.current).toMatchObject({ draft: null, dirty: false, baseFingerprint: null, text: null, epoch: 0 });
  });

  it('starts from a disk version, and then holds what is typed', () => {
    const { result } = renderHook(() => useFileBuffer(ROOT, 'a.rs'));

    act(() => result.current.start(version('one\r\ntwo\r\n')));
    expect(result.current).toMatchObject({ draft: null, dirty: false, baseFingerprint: 'f1', text: 'one\ntwo\n' });

    act(() => result.current.change('one\nTWO\n'));
    expect(result.current).toMatchObject({ draft: 'one\nTWO\n', dirty: true, baseFingerprint: 'f1', text: 'one\nTWO\n' });
  });

  it('keeps a draft when the file starts again, and gives it back to the next one that asks', () => {
    const first = renderHook(() => useFileBuffer(ROOT, 'a.rs'));
    act(() => first.result.current.start(version('one\n')));
    act(() => first.result.current.change('draft\n'));
    first.unmount();

    const second = renderHook(() => useFileBuffer(ROOT, 'a.rs'));
    act(() => second.result.current.start(version('moved on\n', 'f2')));

    expect(second.result.current).toMatchObject({ draft: 'draft\n', dirty: true, baseFingerprint: 'f1' });
  });

  it('discards the draft and moves its epoch', () => {
    const { result } = renderHook(() => useFileBuffer(ROOT, 'a.rs'));
    act(() => result.current.start(version('one\n')));
    act(() => result.current.change('two\n'));

    act(() => result.current.discard());

    expect(result.current).toMatchObject({ draft: null, dirty: false, text: 'one\n', epoch: 1 });
  });

  it('keeps its actions as they are while nothing about the file changes', () => {
    const { result, rerender } = renderHook(() => useFileBuffer(ROOT, 'a.rs'));
    const { start, change, discard } = result.current;

    act(() => result.current.start(version('one\n')));
    rerender();

    expect(result.current.start).toBe(start);
    expect(result.current.change).toBe(change);
    expect(result.current.discard).toBe(discard);
  });
});

describe('useDirtyPaths', () => {
  it('lists the files with unsaved work under a folder, and only those', () => {
    const { result } = renderHook(() => useDirtyPaths(ROOT));
    expect(result.current).toEqual([]);

    act(() => {
      useBufferStore.getState().start(ROOT, 'b.rs', version('b\n', 'f', 'b.rs'));
      useBufferStore.getState().start(ROOT, 'a.rs', version('a\n'));
      useBufferStore.getState().change(ROOT, 'b.rs', 'B\n');
      useBufferStore.getState().change(ROOT, 'a.rs', 'A\n');
    });
    expect(result.current).toEqual(['a.rs', 'b.rs']);

    act(() => useBufferStore.getState().discard(ROOT, 'a.rs'));
    expect(result.current).toEqual(['b.rs']);
  });

  it('keeps the same list while nothing about it changes, and has none without a folder', () => {
    act(() => {
      useBufferStore.getState().start(ROOT, 'a.rs', version('a\n'));
      useBufferStore.getState().change(ROOT, 'a.rs', 'A\n');
    });
    const { result, rerender } = renderHook(() => useDirtyPaths(ROOT));
    const before = result.current;

    act(() => useBufferStore.getState().setSaving(ROOT, 'other.rs', true));
    rerender();
    expect(result.current).toBe(before);

    expect(renderHook(() => useDirtyPaths(null)).result.current).toEqual([]);
  });
});

describe('the guard against losing work', () => {
  it('lets a clean leave go at once', async () => {
    useBufferStore.getState().start(ROOT, 'a.rs', version('a\n'));
    const { result } = renderHook(() => useUnsavedGuard());

    await expect(result.current(ROOT, ['a.rs', 'never-opened.rs'])).resolves.toBe(true);
    expect(useDialogStore.getState().requests).toEqual([]);
  });

  it('asks about the files with unsaved work, and goes on only if the person says so', async () => {
    useBufferStore.getState().start(ROOT, 'a.rs', version('a\n'));
    useBufferStore.getState().start(ROOT, 'b.rs', version('b\n', 'f', 'b.rs'));
    useBufferStore.getState().change(ROOT, 'a.rs', 'A\n');
    const { result } = renderHook(() => useUnsavedGuard());

    const asked = result.current(ROOT, ['a.rs', 'b.rs']);
    const [request] = useDialogStore.getState().requests;
    expect(request).toMatchObject({ kind: 'unsaved', root: ROOT, paths: ['a.rs'] });
    if (request?.kind === 'unsaved') request.resolve(false);

    await expect(asked).resolves.toBe(false);
  });

  it('is the same question for code that is not a component', async () => {
    useBufferStore.getState().start(ROOT, 'a.rs', version('a\n'));
    useBufferStore.getState().change(ROOT, 'a.rs', 'A\n');

    const asked = confirmLeaving(ROOT, ['a.rs']);
    const [request] = useDialogStore.getState().requests;
    if (request?.kind === 'unsaved') request.resolve(true);

    await expect(asked).resolves.toBe(true);
  });
});
