import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { folderFileKey } from '@/shared/files/folderFileKeys';
import { useToastStore } from '@/stores/toastStore';
import { createTestApi } from '@/tests/apiClient';

import { bufferKey, useBufferStore } from '../../stores/bufferStore';
import { useDialogStore, type DialogRequest } from '../../stores/dialogStore';
import { useFileForEdit, useSaveFile } from '../queries';

const ROOT = '/work/app';
const PATH = 'src/a.rs';

const file = (overrides: Partial<Wire.ExplorerFileDto> = {}): Wire.ExplorerFileDto => ({
  root: ROOT,
  path: PATH,
  text: 'one\r\ntwo\r\n',
  lineCount: 2,
  sizeBytes: 10,
  language: 'rust',
  binary: false,
  tooLarge: false,
  fingerprint: 'f1',
  ...overrides,
});
const ok = <T,>(data: T) => ({ ok: true as const, data });

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

function setup(api: Parameters<typeof createTestApi>[0]) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={createTestApi(api)}>{children}</ApiProvider>
    </QueryClientProvider>
  );
  return { queryClient, wrapper };
}

beforeEach(() => {
  useBufferStore.setState({ buffers: {}, saving: {} });
  useDialogStore.setState({ requests: [] });
  useToastStore.setState({ toasts: [] });
});

describe('useFileForEdit', () => {
  it('reads nothing until editing is asked for', () => {
    const explorerReadFile = vi.fn();
    const { wrapper } = setup({ explorerReadFile });

    const { result } = renderHook(() => useFileForEdit(ROOT, PATH, false), { wrapper });

    expect(result.current).toMatchObject({ version: undefined, isPending: false });
    expect(explorerReadFile).not.toHaveBeenCalled();
  });

  it('reads nothing without a file either', () => {
    const explorerReadFile = vi.fn();
    const { wrapper } = setup({ explorerReadFile });

    const { result } = renderHook(() => useFileForEdit(null, null, true), { wrapper });

    expect(result.current).toMatchObject({ version: undefined, isPending: false });
    expect(explorerReadFile).not.toHaveBeenCalled();
  });

  it('gives the file as it is on disk, with the fingerprint a save will carry', async () => {
    const explorerReadFile = vi.fn().mockResolvedValue(ok(file()));
    const { wrapper } = setup({ explorerReadFile });

    const { result } = renderHook(() => useFileForEdit(ROOT, PATH, true), { wrapper });
    expect(result.current).toMatchObject({ version: undefined, isPending: true });

    await waitFor(() => expect(result.current.isPending).toBe(false));
    expect(result.current.version).toEqual({ root: ROOT, path: PATH, text: 'one\r\ntwo\r\n', fingerprint: 'f1' });
    expect(explorerReadFile).toHaveBeenCalledWith(ROOT, PATH);
  });

  it('says why a file cannot be edited', async () => {
    const reads: Record<string, Wire.ExplorerFileDto> = {
      binary: file({ binary: true, text: null, fingerprint: null }),
      large: file({ tooLarge: true, text: null, fingerprint: null }),
      latin1: file({ fingerprint: null }),
    };
    const explorerReadFile = vi.fn(async (_root: string, path: string) => ok(reads[path] as Wire.ExplorerFileDto));
    const { wrapper } = setup({ explorerReadFile });

    const reasons: Record<string, string> = {};
    for (const path of Object.keys(reads)) {
      const { result } = renderHook(() => useFileForEdit(ROOT, path, true), { wrapper });
      await waitFor(() => expect(result.current.version).toBeDefined());
      reasons[path] = (result.current.version as { reason: string }).reason;
    }

    expect(reasons).toEqual({
      binary: "Binary files can't be edited.",
      large: 'This file is too large to edit.',
      latin1: "This file isn't plain UTF-8 text, so Lattice won't edit it.",
    });
  });

  it('says why when the file could not be read', async () => {
    const explorerReadFile = vi.fn().mockResolvedValue({ ok: false, error: 'No such file or folder: src/a.rs' });
    const { wrapper } = setup({ explorerReadFile });

    const { result } = renderHook(() => useFileForEdit(ROOT, PATH, true), { wrapper });

    await waitFor(() => expect(result.current.version).toEqual({ reason: 'No such file or folder: src/a.rs' }));
    expect(result.current.isPending).toBe(false);
  });

  it('reads the file afresh each time editing begins, and shows nothing of the last read meanwhile', async () => {
    const second = deferred<ReturnType<typeof ok<Wire.ExplorerFileDto>>>();
    const explorerReadFile = vi
      .fn()
      .mockResolvedValueOnce(ok(file({ fingerprint: 'f1' })))
      .mockReturnValueOnce(second.promise);
    const { wrapper } = setup({ explorerReadFile });
    const { result, rerender } = renderHook(({ enabled }) => useFileForEdit(ROOT, PATH, enabled), {
      wrapper,
      initialProps: { enabled: true },
    });
    await waitFor(() => expect(result.current.version).toMatchObject({ fingerprint: 'f1' }));

    rerender({ enabled: false });
    expect(result.current).toMatchObject({ version: undefined, isPending: false });

    // The disk moved on while the person was reading; the new session must not start from f1.
    rerender({ enabled: true });
    expect(result.current).toMatchObject({ version: undefined, isPending: true });
    await waitFor(() => expect(explorerReadFile).toHaveBeenCalledTimes(2));

    await act(async () => second.resolve(ok(file({ fingerprint: 'f2', text: 'newer\n' }))));
    await waitFor(() => expect(result.current.version).toMatchObject({ fingerprint: 'f2', text: 'newer\n' }));
  });

  it('keeps the version it gave while the file is read again on request', async () => {
    const again = deferred<ReturnType<typeof ok<Wire.ExplorerFileDto>>>();
    const explorerReadFile = vi
      .fn()
      .mockResolvedValueOnce(ok(file({ fingerprint: 'f1' })))
      .mockReturnValueOnce(again.promise);
    const { wrapper } = setup({ explorerReadFile });
    const { result } = renderHook(() => useFileForEdit(ROOT, PATH, true), { wrapper });
    await waitFor(() => expect(result.current.version).toMatchObject({ fingerprint: 'f1' }));

    act(() => result.current.refetch());
    expect(result.current.version).toMatchObject({ fingerprint: 'f1' });
    expect(result.current.isPending).toBe(false);

    await act(async () => again.resolve(ok(file({ fingerprint: 'f2' }))));
    await waitFor(() => expect(result.current.version).toMatchObject({ fingerprint: 'f2' }));
  });
});

const requests = () => useDialogStore.getState().requests;
const buffer = () => useBufferStore.getState().buffers[bufferKey(ROOT, PATH)];
const answer = (choice: Parameters<Extract<DialogRequest, { kind: 'conflict' }>['resolve']>[0]) => {
  const request = requests().find((one) => one.kind === 'conflict');
  if (request?.kind !== 'conflict') throw new Error('no conflict was asked about');
  act(() => {
    request.resolve(choice);
    useDialogStore.getState().close(request.id);
  });
};
const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));
const startEditing = (text = 'one\n', fingerprint = 'f1') => useBufferStore.getState().start(ROOT, PATH, { text, fingerprint });

describe('useSaveFile', () => {
  it('saves the text against the version the editor started from, and makes it the version to start from', async () => {
    const explorerSaveFile = vi.fn().mockResolvedValue(ok({ kind: 'saved', fingerprint: 'f2' }));
    const { wrapper, queryClient } = setup({ explorerSaveFile });
    const refresh = vi.spyOn(queryClient, 'invalidateQueries');
    startEditing();
    useBufferStore.getState().change(ROOT, PATH, 'one\ntwo\n');
    const { result } = renderHook(() => useSaveFile(), { wrapper });

    const saved = await result.current.save(ROOT, PATH, 'one\ntwo\n');

    expect(saved).toEqual({ kind: 'saved', fingerprint: 'f2' });
    expect(explorerSaveFile).toHaveBeenCalledWith(ROOT, PATH, 'f1', 'one\ntwo\n');
    expect(buffer()).toMatchObject({ baseFingerprint: 'f2', baseText: 'one\ntwo\n', draft: null });
    // Whoever shows the file reads what was written.
    expect(refresh).toHaveBeenCalledWith({ queryKey: folderFileKey(ROOT, PATH) });
    await waitFor(() => expect(result.current.saving(ROOT, PATH)).toBe(false));
  });

  it('saves the text it is given, which the buffer may not have heard yet', async () => {
    const explorerSaveFile = vi.fn().mockResolvedValue(ok({ kind: 'saved', fingerprint: 'f2' }));
    const { wrapper } = setup({ explorerSaveFile });
    startEditing();
    const { result } = renderHook(() => useSaveFile(), { wrapper });

    await result.current.save(ROOT, PATH, 'typed a moment ago\n');

    expect(explorerSaveFile).toHaveBeenCalledWith(ROOT, PATH, 'f1', 'typed a moment ago\n');
    expect(buffer()).toMatchObject({ baseText: 'typed a moment ago\n', draft: null });
  });

  it('knows which file is being saved while it is', async () => {
    const reply = deferred<ReturnType<typeof ok>>();
    const explorerSaveFile = vi.fn().mockReturnValue(reply.promise);
    const { wrapper } = setup({ explorerSaveFile });
    startEditing();
    const { result } = renderHook(() => useSaveFile(), { wrapper });

    let saving: Promise<unknown> = Promise.resolve();
    act(() => {
      saving = result.current.save(ROOT, PATH, 'x\n');
    });
    await waitFor(() => expect(result.current.saving(ROOT, PATH)).toBe(true));
    expect(result.current.saving(ROOT, 'src/other.rs')).toBe(false);

    await act(async () => {
      reply.resolve(ok({ kind: 'saved', fingerprint: 'f2' }));
      await saving;
    });
    expect(result.current.saving(ROOT, PATH)).toBe(false);
  });

  it('saves one after another when asked twice, the second against what the first wrote', async () => {
    const first = deferred<ReturnType<typeof ok>>();
    const explorerSaveFile = vi
      .fn()
      .mockReturnValueOnce(first.promise)
      .mockResolvedValueOnce(ok({ kind: 'saved', fingerprint: 'f3' }));
    const { wrapper } = setup({ explorerSaveFile });
    startEditing();
    const { result } = renderHook(() => useSaveFile(), { wrapper });

    const one = result.current.save(ROOT, PATH, 'a\n');
    const two = result.current.save(ROOT, PATH, 'ab\n');
    await waitFor(() => expect(explorerSaveFile).toHaveBeenCalledTimes(1));
    expect(explorerSaveFile).toHaveBeenLastCalledWith(ROOT, PATH, 'f1', 'a\n');

    first.resolve(ok({ kind: 'saved', fingerprint: 'f2' }));
    await expect(one).resolves.toEqual({ kind: 'saved', fingerprint: 'f2' });
    await expect(two).resolves.toEqual({ kind: 'saved', fingerprint: 'f3' });
    expect(explorerSaveFile).toHaveBeenLastCalledWith(ROOT, PATH, 'f2', 'ab\n');
  });

  describe('a save asked for while another runs', () => {
    it('is of what the buffer holds when its turn comes, not of the text it was asked with', async () => {
      const first = deferred<ReturnType<typeof ok>>();
      const explorerSaveFile = vi
        .fn()
        .mockReturnValueOnce(first.promise)
        .mockResolvedValueOnce(ok({ kind: 'saved', fingerprint: 'f3' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const one = result.current.save(ROOT, PATH, 'v1\n');
      const two = result.current.save(ROOT, PATH, 'v1\n');
      // Typing goes on, and reaches the buffer, while the first save is out.
      useBufferStore.getState().change(ROOT, PATH, 'v2\n');
      first.resolve(ok({ kind: 'saved', fingerprint: 'f2' }));

      await expect(one).resolves.toEqual({ kind: 'saved', fingerprint: 'f2' });
      await expect(two).resolves.toEqual({ kind: 'saved', fingerprint: 'f3' });
      expect(explorerSaveFile).toHaveBeenNthCalledWith(2, ROOT, PATH, 'f2', 'v2\n');
      expect(buffer()).toMatchObject({ baseFingerprint: 'f3', baseText: 'v2\n', draft: null });
    });

    it('is one save for however many were asked, and none when nothing was typed since the one before', async () => {
      const first = deferred<ReturnType<typeof ok>>();
      const explorerSaveFile = vi.fn().mockReturnValueOnce(first.promise);
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const one = result.current.save(ROOT, PATH, 'a\n');
      const two = result.current.save(ROOT, PATH, 'a\n');
      const three = result.current.save(ROOT, PATH, 'a\n');
      expect(three).toBe(two);
      first.resolve(ok({ kind: 'saved', fingerprint: 'f2' }));

      await expect(one).resolves.toEqual({ kind: 'saved', fingerprint: 'f2' });
      await expect(two).resolves.toEqual({ kind: 'saved', fingerprint: 'f2' });
      expect(explorerSaveFile).toHaveBeenCalledTimes(1);
    });

    it('is not made when the one before it was stopped', async () => {
      const first = deferred<ReturnType<typeof ok>>();
      const explorerSaveFile = vi.fn().mockReturnValueOnce(first.promise);
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const one = result.current.save(ROOT, PATH, 'a\n');
      const two = result.current.save(ROOT, PATH, 'ab\n');
      first.resolve(ok({ kind: 'conflict', fingerprint: 'f9', text: 'the disk\'s version\n' }));
      await waitFor(() => expect(requests()).toHaveLength(1));
      answer({ kind: 'cancel' });

      await expect(one).resolves.toEqual({ kind: 'cancelled' });
      await expect(two).resolves.toEqual({ kind: 'cancelled' });
      expect(explorerSaveFile).toHaveBeenCalledTimes(1);
      expect(buffer()).toMatchObject({ baseFingerprint: 'f1', draft: 'ab\n' });
    });

    it('is not made when the text under the editor was replaced meanwhile, and does not undo the choice', async () => {
      const first = deferred<ReturnType<typeof ok>>();
      const explorerSaveFile = vi
        .fn()
        .mockReturnValueOnce(first.promise)
        .mockResolvedValueOnce(ok({ kind: 'saved', fingerprint: 'f10' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const one = result.current.save(ROOT, PATH, 'a\n');
      const two = result.current.save(ROOT, PATH, 'a\n');
      first.resolve(ok({ kind: 'conflict', fingerprint: 'f9', text: 'the disk\'s version\n' }));
      await waitFor(() => expect(requests()).toHaveLength(1));
      answer({ kind: 'save-merged', text: 'both\n' });

      await expect(one).resolves.toEqual({ kind: 'saved', fingerprint: 'f10' });
      await expect(two).resolves.toEqual({ kind: 'cancelled' });
      expect(explorerSaveFile).toHaveBeenCalledTimes(2);
      expect(buffer()).toMatchObject({ baseFingerprint: 'f10', baseText: 'both\n', draft: null });
    });
  });

  describe('a write made from a version it names', () => {
    it('is against that version, not the buffer\'s', async () => {
      const explorerSaveFile = vi.fn().mockResolvedValue(ok({ kind: 'saved', fingerprint: 'f3' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing('one\n', 'f1');
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      await result.current.save(ROOT, PATH, 'one\ntwo\n', 'f0');

      expect(explorerSaveFile).toHaveBeenCalledWith(ROOT, PATH, 'f0', 'one\ntwo\n');
    });

    it('is what the editors show once it is saved, as no editor typed it', async () => {
      const explorerSaveFile = vi.fn().mockResolvedValue(ok({ kind: 'saved', fingerprint: 'f2' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing('one\n', 'f1');
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      await result.current.save(ROOT, PATH, 'one\ntwo\n', 'f1');

      expect(buffer()).toMatchObject({ baseFingerprint: 'f2', baseText: 'one\ntwo\n', draft: null, epoch: 1 });
    });

    it('is its own text against its own version when another save came first, so it can meet the disk\'s change instead of writing over it', async () => {
      const first = deferred<ReturnType<typeof ok>>();
      const explorerSaveFile = vi
        .fn()
        .mockReturnValueOnce(first.promise)
        .mockResolvedValueOnce(ok({ kind: 'conflict', fingerprint: 'f2', text: 'first applied\n' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing('one\n', 'f1');
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const one = result.current.save(ROOT, PATH, 'first applied\n', 'f1');
      const two = result.current.save(ROOT, PATH, 'second applied\n', 'f1');
      first.resolve(ok({ kind: 'saved', fingerprint: 'f2' }));
      await one;
      await waitFor(() => expect(requests()).toHaveLength(1));

      // The second was made from f1, and the disk is f2 now: the person is asked, and nothing was written over it.
      expect(explorerSaveFile).toHaveBeenNthCalledWith(2, ROOT, PATH, 'f1', 'second applied\n');
      expect(requests()[0]).toMatchObject({ kind: 'conflict', mine: 'second applied\n', disk: { text: 'first applied\n' } });
      answer({ kind: 'cancel' });
      await expect(two).resolves.toEqual({ kind: 'cancelled' });
    });
  });

  it('takes a text with the file\'s own line endings as the editor\'s, so what it saved is not left unsaved', async () => {
    const explorerSaveFile = vi.fn().mockResolvedValue(ok({ kind: 'saved', fingerprint: 'f2' }));
    const { wrapper } = setup({ explorerSaveFile });
    startEditing('one\r\ntwo\r\n', 'f1');
    const { result } = renderHook(() => useSaveFile(), { wrapper });

    await result.current.save(ROOT, PATH, 'one\r\nthree\r\n', 'f1');

    expect(explorerSaveFile).toHaveBeenCalledWith(ROOT, PATH, 'f1', 'one\nthree\n');
    expect(buffer()).toMatchObject({ baseFingerprint: 'f2', baseText: 'one\nthree\n', draft: null });
  });

  describe('when the file changed on disk', () => {
    const conflict = { kind: 'conflict', fingerprint: 'f9', text: 'the disk\'s version\n' };

    it('asks, and on Keep mine saves again against the disk\'s version', async () => {
      const explorerSaveFile = vi
        .fn()
        .mockResolvedValueOnce(ok(conflict))
        .mockResolvedValueOnce(ok({ kind: 'saved', fingerprint: 'f10' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const saving = result.current.save(ROOT, PATH, 'mine\n');
      await waitFor(() => expect(requests()).toHaveLength(1));
      expect(requests()[0]).toMatchObject({
        kind: 'conflict',
        root: ROOT,
        path: PATH,
        mine: 'mine\n',
        disk: { text: 'the disk\'s version\n', fingerprint: 'f9' },
      });
      answer({ kind: 'keep-mine' });

      await expect(saving).resolves.toEqual({ kind: 'saved', fingerprint: 'f10' });
      expect(explorerSaveFile).toHaveBeenNthCalledWith(1, ROOT, PATH, 'f1', 'mine\n');
      expect(explorerSaveFile).toHaveBeenNthCalledWith(2, ROOT, PATH, 'f9', 'mine\n');
      expect(buffer()).toMatchObject({ baseFingerprint: 'f10', baseText: 'mine\n', draft: null });
    });

    it('on Save this saves the merged text, which becomes what the editors show', async () => {
      const explorerSaveFile = vi
        .fn()
        .mockResolvedValueOnce(ok(conflict))
        .mockResolvedValueOnce(ok({ kind: 'saved', fingerprint: 'f10' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const saving = result.current.save(ROOT, PATH, 'mine\n');
      await waitFor(() => expect(requests()).toHaveLength(1));
      answer({ kind: 'save-merged', text: 'both\n' });

      await expect(saving).resolves.toEqual({ kind: 'saved', fingerprint: 'f10' });
      expect(explorerSaveFile).toHaveBeenNthCalledWith(2, ROOT, PATH, 'f9', 'both\n');
      expect(buffer()).toMatchObject({ baseFingerprint: 'f10', baseText: 'both\n', draft: null, epoch: 1 });
    });

    it('on Use the disk version drops the draft and takes the disk\'s text', async () => {
      const explorerSaveFile = vi.fn().mockResolvedValue(ok(conflict));
      const { wrapper, queryClient } = setup({ explorerSaveFile });
      const refresh = vi.spyOn(queryClient, 'invalidateQueries');
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const saving = result.current.save(ROOT, PATH, 'mine\n');
      await waitFor(() => expect(requests()).toHaveLength(1));
      answer({ kind: 'use-disk' });

      await expect(saving).resolves.toEqual({ kind: 'cancelled' });
      expect(explorerSaveFile).toHaveBeenCalledTimes(1);
      expect(buffer()).toMatchObject({ baseFingerprint: 'f9', baseText: 'the disk\'s version\n', draft: null, epoch: 1 });
      expect(refresh).toHaveBeenCalledWith({ queryKey: folderFileKey(ROOT, PATH) });
    });

    it('on Cancel leaves the draft as it was', async () => {
      const explorerSaveFile = vi.fn().mockResolvedValue(ok(conflict));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const saving = result.current.save(ROOT, PATH, 'mine\n');
      await waitFor(() => expect(requests()).toHaveLength(1));
      answer({ kind: 'cancel' });

      await expect(saving).resolves.toEqual({ kind: 'cancelled' });
      expect(explorerSaveFile).toHaveBeenCalledTimes(1);
      expect(buffer()).toMatchObject({ baseFingerprint: 'f1', draft: 'mine\n' });
    });

    it('asks again when the file changes again before the save lands', async () => {
      const explorerSaveFile = vi
        .fn()
        .mockResolvedValueOnce(ok(conflict))
        .mockResolvedValueOnce(ok({ ...conflict, fingerprint: 'f11' }))
        .mockResolvedValueOnce(ok({ kind: 'saved', fingerprint: 'f12' }));
      const { wrapper } = setup({ explorerSaveFile });
      startEditing();
      const { result } = renderHook(() => useSaveFile(), { wrapper });

      const saving = result.current.save(ROOT, PATH, 'mine\n');
      await waitFor(() => expect(requests()).toHaveLength(1));
      answer({ kind: 'keep-mine' });
      await waitFor(() => expect(requests()).toHaveLength(1));
      answer({ kind: 'keep-mine' });

      await expect(saving).resolves.toEqual({ kind: 'saved', fingerprint: 'f12' });
      expect(explorerSaveFile).toHaveBeenNthCalledWith(3, ROOT, PATH, 'f11', 'mine\n');
    });
  });

  it('says why in a toast when the save fails, and settles as cancelled', async () => {
    const explorerSaveFile = vi.fn().mockResolvedValue({ ok: false, error: 'a.rs is read-only. Change its permissions to save it.' });
    const { wrapper } = setup({ explorerSaveFile });
    startEditing();
    const { result } = renderHook(() => useSaveFile(), { wrapper });

    const saved = await result.current.save(ROOT, PATH, 'mine\n');

    expect(saved).toEqual({ kind: 'cancelled' });
    expect(toasts()).toEqual([{ title: "Couldn't save a.rs", message: 'a.rs is read-only. Change its permissions to save it.' }]);
    // The work is still the person's.
    expect(buffer()).toMatchObject({ baseFingerprint: 'f1', draft: 'mine\n' });
    await waitFor(() => expect(result.current.saving(ROOT, PATH)).toBe(false));
  });

  it('says so when the file was never opened for editing', async () => {
    const explorerSaveFile = vi.fn();
    const { wrapper } = setup({ explorerSaveFile });
    const { result } = renderHook(() => useSaveFile(), { wrapper });

    await expect(result.current.save(ROOT, PATH, 'x')).resolves.toEqual({ kind: 'cancelled' });

    expect(explorerSaveFile).not.toHaveBeenCalled();
    expect(toasts()).toEqual([{ title: "Couldn't save a.rs", message: 'The file is not open for editing.' }]);
  });
});
