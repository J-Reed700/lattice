import type { ReactNode } from 'react';

import { EditorState, type Extension } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { useFileBuffer } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';

import { flushPendingEdit } from '../../stores/explorerStore';
import { useExplorerEdit } from '../useExplorerEdit';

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

const explorerReadFile = vi.fn();
const explorerSaveFile = vi.fn();

let lastBuffer: { result: { current: ReturnType<typeof useFileBuffer> } } | null = null;

function mountHooks(initial: { enabled: boolean } = { enabled: true }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>
      <ApiProvider client={createTestApi({ explorerReadFile, explorerSaveFile })}>{children}</ApiProvider>
    </QueryClientProvider>
  );
  const edit = renderHook(({ enabled }) => useExplorerEdit(ROOT, PATH, enabled), { wrapper, initialProps: initial });
  // What the file's buffer holds, as another part of the screen sees it.
  const buffer = renderHook(() => useFileBuffer(ROOT, PATH), { wrapper });
  lastBuffer = buffer;
  return { edit, buffer, wrapper };
}

const views: EditorView[] = [];
function attach(extension: Extension, doc: string) {
  const host = document.createElement('div');
  document.body.append(host);
  const view = new EditorView({
    parent: host,
    state: EditorState.create({ doc, extensions: [extension, EditorView.contentAttributes.of({ tabindex: '0' })] }),
  });
  views.push(view);
  return view;
}
const ready = async (edit: ReturnType<typeof mountHooks>['edit']) => {
  await waitFor(() => expect(edit.result.current.phase).toBe('ready'));
  return attach(edit.result.current.extension as Extension, edit.result.current.startText ?? '');
};
const type = (view: EditorView, text: string) => act(() => view.dispatch({ changes: { from: view.state.doc.length, insert: text } }));
const pressSave = (view: EditorView) =>
  act(() => {
    view.contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 's', ctrlKey: true, bubbles: true, cancelable: true }));
  });

beforeEach(() => {
  vi.clearAllMocks();
  explorerReadFile.mockResolvedValue({ ok: true, data: file() });
  explorerSaveFile.mockResolvedValue({ ok: true, data: { kind: 'saved', fingerprint: 'f2' } });
});

afterEach(() => {
  // Drafts outlive an editor by design, so one test's typing would be the next one's starting point.
  const left = lastBuffer;
  lastBuffer = null;
  if (left) act(() => left.result.current.discard());
  for (const view of views.splice(0)) {
    view.dom.parentElement?.remove();
    view.destroy();
  }
});

describe('useExplorerEdit', () => {
  it('is off, and reads nothing, until Edit mode is on', () => {
    const { edit } = mountHooks({ enabled: false });

    expect(edit.result.current).toEqual({ phase: 'off', reason: null, extension: null, startText: null, liveText: null });
    expect(explorerReadFile).not.toHaveBeenCalled();
  });

  it('reads the file afresh, then gives an editor that starts from it in the editor\'s own line breaks', async () => {
    const { edit, buffer } = mountHooks();
    expect(edit.result.current.phase).toBe('loading');

    await waitFor(() => expect(edit.result.current.phase).toBe('ready'));

    expect(explorerReadFile).toHaveBeenCalledWith(ROOT, PATH);
    expect(edit.result.current).toMatchObject({ reason: null, startText: 'one\ntwo\n', liveText: 'one\ntwo\n' });
    expect(edit.result.current.extension).not.toBeNull();
    expect(buffer.result.current).toMatchObject({ baseFingerprint: 'f1', dirty: false });
  });

  it('says so when the fresh read finds the file cannot be edited', async () => {
    explorerReadFile.mockResolvedValue({ ok: true, data: file({ binary: true, text: null, fingerprint: null }) });
    const { edit } = mountHooks();

    await waitFor(() => expect(edit.result.current.phase).toBe('unavailable'));

    expect(edit.result.current).toMatchObject({ reason: "Binary files can't be edited.", extension: null, startText: null });
  });

  it('starts from the draft the buffer already holds, which stays against the version it was made from', async () => {
    explorerReadFile.mockResolvedValue({ ok: true, data: file({ fingerprint: 'f-newer', text: 'moved on\n' }) });
    const { edit, buffer } = mountHooks({ enabled: false });
    act(() => buffer.result.current.start({ root: ROOT, path: PATH, text: 'one\ntwo\n', fingerprint: 'f1' }));
    act(() => buffer.result.current.change('one\ntwo\nthree\n'));

    edit.rerender({ enabled: true });
    await waitFor(() => expect(edit.result.current.phase).toBe('ready'));

    expect(edit.result.current.startText).toBe('one\ntwo\nthree\n');
    expect(buffer.result.current).toMatchObject({ baseFingerprint: 'f1', dirty: true });
  });

  it('takes the newer version when the buffer was clean', async () => {
    const { edit, buffer } = mountHooks({ enabled: false });
    act(() => buffer.result.current.start({ root: ROOT, path: PATH, text: 'older\n', fingerprint: 'f0' }));

    edit.rerender({ enabled: true });
    await waitFor(() => expect(edit.result.current.phase).toBe('ready'));

    expect(edit.result.current.startText).toBe('one\ntwo\n');
    expect(buffer.result.current).toMatchObject({ baseFingerprint: 'f1', dirty: false });
  });

  it('is off again, and the next time starts afresh, when Edit mode goes off and on', async () => {
    const { edit } = mountHooks();
    await waitFor(() => expect(edit.result.current.phase).toBe('ready'));

    edit.rerender({ enabled: false });
    expect(edit.result.current.phase).toBe('off');

    edit.rerender({ enabled: true });
    expect(edit.result.current.phase).toBe('loading');
    await waitFor(() => expect(edit.result.current.phase).toBe('ready'));
    expect(explorerReadFile).toHaveBeenCalledTimes(2);
  });

  it('keeps the same editor extension from render to render', async () => {
    const { edit } = mountHooks();
    await waitFor(() => expect(edit.result.current.phase).toBe('ready'));
    const extension = edit.result.current.extension;

    edit.rerender({ enabled: true });

    expect(edit.result.current.extension).toBe(extension);
  });

  it('tells the buffer what was typed a beat after the typing, and keeps the editor\'s starting text as it was', async () => {
    const { edit, buffer } = mountHooks();
    const view = await ready(edit);

    type(view, 'three\n');
    expect(buffer.result.current.dirty).toBe(false);

    await waitFor(() => expect(buffer.result.current.draft).toBe('one\ntwo\nthree\n'), { timeout: 2000 });
    expect(edit.result.current.startText).toBe('one\ntwo\n');
    await waitFor(() => expect(edit.result.current.liveText).toBe('one\ntwo\nthree\n'));
  });

  it('hands over what is waiting when asked, as a change of file asks', async () => {
    const { edit, buffer } = mountHooks();
    const view = await ready(edit);
    type(view, 'x');

    act(() => flushPendingEdit());

    await waitFor(() => expect(buffer.result.current.draft).toBe('one\ntwo\nx'));
  });

  it('hands over what is waiting when the editor goes away', async () => {
    const { edit, buffer } = mountHooks();
    const view = await ready(edit);
    type(view, 'x');

    edit.unmount();

    await waitFor(() => expect(buffer.result.current.draft).toBe('one\ntwo\nx'));
  });

  it('saves on Mod-S what was typed, against the version the editor started from, without waiting for the beat', async () => {
    const { edit, buffer } = mountHooks();
    const view = await ready(edit);
    type(view, 'three\n');

    pressSave(view);

    await waitFor(() => expect(explorerSaveFile).toHaveBeenCalledWith(ROOT, PATH, 'f1', 'one\ntwo\nthree\n'));
    await waitFor(() => expect(buffer.result.current).toMatchObject({ baseFingerprint: 'f2', dirty: false }));
    // The editor goes on from where it was; it is not started again.
    expect(edit.result.current.startText).toBe('one\ntwo\n');
  });

  it('saves nothing when nothing was changed', async () => {
    const { edit } = mountHooks();
    const view = await ready(edit);

    pressSave(view);

    expect(explorerSaveFile).not.toHaveBeenCalled();
  });

  it('starts the editor again from the text that replaces its own, as when the draft is thrown away', async () => {
    const { edit, buffer } = mountHooks({ enabled: false });
    act(() => buffer.result.current.start({ root: ROOT, path: PATH, text: 'one\ntwo\n', fingerprint: 'f1' }));
    act(() => buffer.result.current.change('one\ntwo\nthree\n'));
    edit.rerender({ enabled: true });
    await waitFor(() => expect(edit.result.current.startText).toBe('one\ntwo\nthree\n'));

    const before = buffer.result.current.epoch;
    act(() => buffer.result.current.discard());

    await waitFor(() => expect(edit.result.current.startText).toBe('one\ntwo\n'));
    expect(buffer.result.current.epoch).toBe(before + 1);
  });
});
