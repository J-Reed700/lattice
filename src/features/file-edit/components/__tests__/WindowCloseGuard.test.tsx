import { render, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { flushPendingSaves, registerPendingSave } from '@/lib/pendingSaves';
import { heldForShutdown } from '@/lib/shutdownHolds';
import { requestWindowReload } from '@/shared/runtime/reloadGuard';
import { useToastStore } from '@/stores/toastStore';

import { useBufferStore } from '../../stores/bufferStore';
import { useDialogStore, type DialogRequest } from '../../stores/dialogStore';
import { registerEditorFlush } from '../../stores/editorFlush';
import { WindowCloseGuard } from '../WindowCloseGuard';

const h = vi.hoisted(() => ({ tauri: true, close: vi.fn() }));
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => h.tauri }));
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ close: h.close }) }));

const APP = '/work/app';
const OTHER = '/work/other';

const dirty = (root: string, path: string) => {
  useBufferStore.getState().start(root, path, { text: 'one\n', fingerprint: 'f1' });
  useBufferStore.getState().change(root, path, 'two\n');
};

type Unsaved = Extract<DialogRequest, { kind: 'unsaved' }>;
const questions = () => useDialogStore.getState().requests.filter((request): request is Unsaved => request.kind === 'unsaved');

/** The person's answer: Discard drops the work and goes on, anything else stays. */
const answer = (request: Unsaved, discard: boolean) => {
  if (discard) for (const path of request.paths) useBufferStore.getState().discard(request.root, path);
  request.resolve(discard);
  useDialogStore.getState().close(request.id);
};

beforeEach(() => {
  vi.clearAllMocks();
  h.tauri = true;
  h.close.mockResolvedValue(undefined);
  useBufferStore.setState({ buffers: {}, saving: {} });
  useDialogStore.setState({ requests: [] });
  useToastStore.setState({ toasts: [] });
});

afterEach(() => {
  // A question left open would hold its promise, and the guard's `asking`, for the next test.
  for (const request of questions()) request.resolve(false);
});

describe('the window closing', () => {
  it('goes ahead when there is nothing unsaved', () => {
    render(<WindowCloseGuard />);

    expect(heldForShutdown()).toBe(false);

    expect(questions()).toEqual([]);
    expect(h.close).not.toHaveBeenCalled();
  });

  it('is held, and asked about, while a file has unsaved work; and closes once the person has gone on', async () => {
    dirty(APP, 'src/a.rs');
    render(<WindowCloseGuard />);

    expect(heldForShutdown()).toBe(true);
    await waitFor(() => expect(questions()).toHaveLength(1));
    expect(questions()[0]).toMatchObject({ root: APP, paths: ['src/a.rs'] });
    expect(h.close).not.toHaveBeenCalled();

    answer(questions()[0] as Unsaved, true);

    await waitFor(() => expect(h.close).toHaveBeenCalledOnce());
    // The close asks again, as every close does, and now there is nothing to hold it.
    expect(heldForShutdown()).toBe(false);
  });

  it('stays open when the person chooses to stay, and asks again at the next close', async () => {
    dirty(APP, 'src/a.rs');
    render(<WindowCloseGuard />);
    heldForShutdown();
    await waitFor(() => expect(questions()).toHaveLength(1));

    answer(questions()[0] as Unsaved, false);
    await waitFor(() => expect(questions()).toHaveLength(0));

    expect(h.close).not.toHaveBeenCalled();
    expect(heldForShutdown()).toBe(true);
    await waitFor(() => expect(questions()).toHaveLength(1));
  });

  it('asks about every folder with unsaved work, one after the other, and closes after the last', async () => {
    dirty(APP, 'src/a.rs');
    dirty(OTHER, 'lib/b.rs');
    render(<WindowCloseGuard />);

    heldForShutdown();
    await waitFor(() => expect(questions()).toHaveLength(1));
    expect(questions()[0]?.root).toBe(APP);
    answer(questions()[0] as Unsaved, true);
    await waitFor(() => expect(questions()[0]?.root).toBe(OTHER));
    expect(h.close).not.toHaveBeenCalled();
    answer(questions()[0] as Unsaved, true);

    await waitFor(() => expect(h.close).toHaveBeenCalledOnce());
  });

  it('asks once, however many times the window is asked to close while the question is open', async () => {
    dirty(APP, 'src/a.rs');
    render(<WindowCloseGuard />);

    expect(heldForShutdown()).toBe(true);
    expect(heldForShutdown()).toBe(true);
    await waitFor(() => expect(questions()).toHaveLength(1));

    expect(questions()).toHaveLength(1);
  });

  it('takes what the editors have not handed over yet before it looks', async () => {
    useBufferStore.getState().start(APP, 'src/a.rs', { text: 'one\n', fingerprint: 'f1' });
    const unregister = registerEditorFlush(() => useBufferStore.getState().change(APP, 'src/a.rs', 'typed a moment ago\n'));
    try {
      render(<WindowCloseGuard />);

      expect(heldForShutdown()).toBe(true);

      await waitFor(() => expect(questions()).toHaveLength(1));
    } finally {
      unregister();
    }
  });

  it('says so when the window will not close after all the work is dealt with', async () => {
    h.close.mockRejectedValue(new Error('Not allowed'));
    dirty(APP, 'src/a.rs');
    render(<WindowCloseGuard />);
    heldForShutdown();
    await waitFor(() => expect(questions()).toHaveLength(1));

    answer(questions()[0] as Unsaved, true);

    await waitFor(() => expect(useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }))).toEqual([
      { title: "Couldn't close the window", message: 'Not allowed' },
    ]));
  });

  it('is not held at all outside the desktop app, which has no native close to wait for', () => {
    h.tauri = false;
    dirty(APP, 'src/a.rs');
    render(<WindowCloseGuard />);

    expect(heldForShutdown()).toBe(false);
    expect(questions()).toEqual([]);
  });

  it('asks the webview to question a reload while a file has unsaved work, in the desktop app or not', () => {
    h.tauri = false;
    render(<WindowCloseGuard />);
    const reload = () => window.dispatchEvent(new Event('beforeunload', { cancelable: true }));

    expect(reload()).toBe(true);
    dirty(APP, 'src/a.rs');
    expect(reload()).toBe(false);
  });

  it('stops holding the close when it is taken away', () => {
    dirty(APP, 'src/a.rs');
    const { unmount } = render(<WindowCloseGuard />);
    unmount();

    expect(heldForShutdown()).toBe(false);
  });
});

describe('in-app reload guard', () => {
  it('reloads immediately when there are no unsaved edits', async () => {
    render(<WindowCloseGuard />);
    const reload = vi.fn();

    await requestWindowReload(reload);

    expect(reload).toHaveBeenCalledOnce();
    expect(questions()).toEqual([]);
  });

  it('asks about unsaved edits and aborts reload when the person chooses to stay', async () => {
    dirty(APP, 'src/a.rs');
    render(<WindowCloseGuard />);
    const reload = vi.fn();

    const pending = requestWindowReload(reload);
    await waitFor(() => expect(questions()).toHaveLength(1));
    expect(reload).not.toHaveBeenCalled();

    answer(questions()[0] as Unsaved, false);
    await pending;

    expect(reload).not.toHaveBeenCalled();
  });

  it('reloads once the person confirms discarding unsaved edits', async () => {
    dirty(APP, 'src/a.rs');
    render(<WindowCloseGuard />);
    const reload = vi.fn();

    const pending = requestWindowReload(reload);
    await waitFor(() => expect(questions()).toHaveLength(1));

    answer(questions()[0] as Unsaved, true);
    await pending;

    expect(reload).toHaveBeenCalledOnce();
  });
});

describe('what else flushes saves', () => {
  it('is not asked a question, and does not close the window, when another feature saves before its own work', async () => {
    // A journal synthesis, leaving a lesson: they flush pending saves with the app staying open.
    const save = vi.fn().mockResolvedValue(true);
    const unregister = registerPendingSave(save);
    try {
      dirty(APP, 'src/a.rs');
      render(<WindowCloseGuard />);

      expect(await flushPendingSaves()).toBe(true);

      expect(save).toHaveBeenCalledOnce();
      expect(questions()).toEqual([]);
      expect(h.close).not.toHaveBeenCalled();
    } finally {
      unregister();
    }
  });
});
