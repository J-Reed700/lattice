import type { ReactNode } from 'react';

import { EditorView } from '@codemirror/view';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { useToastStore } from '@/stores/toastStore';
import { createTestApi } from '@/tests/apiClient';

import { confirmLeaving } from '../../hooks/useUnsavedGuard';
import { useBufferStore } from '../../stores/bufferStore';
import { askConflict, askUnsaved, useDialogStore } from '../../stores/dialogStore';
import { FileEditDialogs } from '../FileEditDialogs';

const ROOT = '/work/app';

const explorerSaveFile = vi.fn();

function show(children: ReactNode = <FileEditDialogs />) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ApiProvider client={createTestApi({ explorerSaveFile })}>{children}</ApiProvider>
    </QueryClientProvider>,
  );
}

const conflictQuestion = (overrides: Partial<Parameters<typeof askConflict>[0]> = {}) =>
  askConflict({ root: ROOT, path: 'src/main.rs', mine: 'mine\nline\n', disk: { text: 'disk\nline\n', fingerprint: 'f9' }, ...overrides });

const ask = <T,>(question: () => Promise<T>) => {
  let asked!: Promise<T>;
  act(() => {
    asked = question();
  });
  return asked;
};

/** The two sides of the comparison that is open: the disk's, then the person's. */
const sides = () => {
  const found = document.querySelectorAll<HTMLElement>('.cm-mergeViewEditor .cm-editor');
  expect(found).toHaveLength(2);
  return [...found].map((editor) => EditorView.findFromDOM(editor) as EditorView);
};

const dirty = (path: string, base: string, draft: string, fingerprint = 'f1') => {
  useBufferStore.getState().start(ROOT, path, { text: base, fingerprint });
  useBufferStore.getState().change(ROOT, path, draft);
};
const buffer = (path: string) => useBufferStore.getState().buffers[`${ROOT}\u0000${path}`];

beforeEach(() => {
  vi.clearAllMocks();
  useBufferStore.setState({ buffers: {}, saving: {} });
  useDialogStore.setState({ requests: [] });
  useToastStore.setState({ toasts: [] });
});

describe('the conflict dialog', () => {
  it('shows nothing until something is asked', () => {
    show();

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('is titled for what happened and offers the four ways out', async () => {
    show();
    void ask(() => conflictQuestion());

    const dialog = await screen.findByRole('dialog', { name: 'This file changed on disk' });
    expect(within(dialog).getByText(/main\.rs/)).toBeInTheDocument();
    expect(within(dialog).getByText(/nothing has been saved/i)).toBeInTheDocument();
    for (const name of [/^Compare/, /^Keep mine/, /^Use the disk version/, /^Cancel$/]) {
      expect(within(dialog).getByRole('button', { name })).toBeInTheDocument();
    }
  });

  it.each([
    [/^Keep mine/, { kind: 'keep-mine' }],
    [/^Use the disk version/, { kind: 'use-disk' }],
    [/^Cancel$/, { kind: 'cancel' }],
  ])('answers %s', async (button, choice) => {
    const user = userEvent.setup();
    show();
    const asked = ask(() => conflictQuestion());

    await user.click(await screen.findByRole('button', { name: button }));

    await expect(asked).resolves.toEqual(choice);
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(useDialogStore.getState().requests).toEqual([]);
  });

  it('is a cancel to press Escape', async () => {
    const user = userEvent.setup();
    show();
    const asked = ask(() => conflictQuestion());
    await screen.findByRole('dialog');

    await user.keyboard('{Escape}');

    await expect(asked).resolves.toEqual({ kind: 'cancel' });
  });

  it('compares the disk\'s version with the person\'s, and saves what the right side comes to', async () => {
    const user = userEvent.setup();
    show();
    const asked = ask(() => conflictQuestion());

    await user.click(await screen.findByRole('button', { name: /^Compare/ }));

    const editors = await waitFor(() => {
      const found = document.querySelectorAll<HTMLElement>('.cm-mergeViewEditor .cm-editor');
      expect(found).toHaveLength(2);
      return found;
    });
    const [left, right] = [...editors].map((editor) => EditorView.findFromDOM(editor) as EditorView);
    expect(left?.state.doc.toString()).toBe('disk\nline\n');
    expect(right?.state.doc.toString()).toBe('mine\nline\n');
    // The disk's side is for reading; the person's is for editing.
    expect(left?.state.readOnly).toBe(true);
    expect(right?.state.readOnly).toBe(false);

    act(() => right?.dispatch({ changes: { from: 0, to: 4, insert: 'both' } }));
    await user.click(screen.getByRole('button', { name: 'Save this' }));

    await expect(asked).resolves.toEqual({ kind: 'save-merged', text: 'both\nline\n' });
  });

  it('saves the text it was given when the right side was not changed, and can go back', async () => {
    const user = userEvent.setup();
    show();
    const asked = ask(() => conflictQuestion());
    await user.click(await screen.findByRole('button', { name: /^Compare/ }));

    await user.click(await screen.findByRole('button', { name: 'Back' }));
    expect(screen.getByRole('button', { name: /^Keep mine/ })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /^Compare/ }));
    await user.click(await screen.findByRole('button', { name: 'Save this' }));

    await expect(asked).resolves.toEqual({ kind: 'save-merged', text: 'mine\nline\n' });
  });
});

describe('the comparison in the conflict dialog', () => {
  it('names its two sides', async () => {
    const user = userEvent.setup();
    show();
    void ask(() => conflictQuestion());

    await user.click(await screen.findByRole('button', { name: /^Compare/ }));

    expect(await screen.findByText('On disk')).toBeInTheDocument();
    expect(screen.getByText('Your version')).toBeInTheDocument();
  });

  it('opens again, after Back, with what the right side was changed to, which is what Save this saves', async () => {
    const user = userEvent.setup();
    show();
    const asked = ask(() => conflictQuestion());
    await user.click(await screen.findByRole('button', { name: /^Compare/ }));
    const [, right] = await waitFor(sides);
    act(() => right?.dispatch({ changes: { from: 0, to: 4, insert: 'both' } }));

    await user.click(screen.getByRole('button', { name: 'Back' }));
    await user.click(screen.getByRole('button', { name: /^Compare/ }));

    const [, again] = await waitFor(sides);
    expect(again?.state.doc.toString()).toBe('both\nline\n');
    await user.click(screen.getByRole('button', { name: 'Save this' }));
    await expect(asked).resolves.toEqual({ kind: 'save-merged', text: 'both\nline\n' });
  });
});

describe('the unsaved-work dialog', () => {
  it('names the files, and Cancel stays', async () => {
    const user = userEvent.setup();
    dirty('src/a.rs', 'a\n', 'A\n');
    dirty('b.rs', 'b\n', 'B\n');
    show();
    const asked = ask(() => confirmLeaving(ROOT, ['src/a.rs', 'b.rs']));

    const dialog = await screen.findByRole('dialog', { name: 'Save your changes?' });
    expect(within(dialog).getByText('a.rs')).toBeInTheDocument();
    expect(within(dialog).getByText('b.rs')).toBeInTheDocument();
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));

    await expect(asked).resolves.toBe(false);
    expect(buffer('src/a.rs')?.draft).toBe('A\n');
  });

  it('says "this file" for one', async () => {
    dirty('a.rs', 'a\n', 'A\n');
    show();
    void ask(() => confirmLeaving(ROOT, ['a.rs']));

    expect(await screen.findByRole('dialog', { name: 'Save your changes to this file?' })).toBeInTheDocument();
  });

  it('Discard drops the work and lets the person go on', async () => {
    const user = userEvent.setup();
    dirty('a.rs', 'a\n', 'A\n');
    show();
    const asked = ask(() => confirmLeaving(ROOT, ['a.rs']));

    await user.click(await screen.findByRole('button', { name: 'Discard' }));

    await expect(asked).resolves.toBe(true);
    expect(buffer('a.rs')).toMatchObject({ draft: null, baseText: 'a\n' });
    expect(explorerSaveFile).not.toHaveBeenCalled();
  });

  it('Save writes each file against the version it started from, then lets the person go on', async () => {
    const user = userEvent.setup();
    explorerSaveFile
      .mockResolvedValueOnce({ ok: true, data: { kind: 'saved', fingerprint: 'g1' } })
      .mockResolvedValueOnce({ ok: true, data: { kind: 'saved', fingerprint: 'g2' } });
    dirty('a.rs', 'a\n', 'A\n', 'f-a');
    dirty('b.rs', 'b\n', 'B\n', 'f-b');
    show();
    const asked = ask(() => confirmLeaving(ROOT, ['a.rs', 'b.rs']));

    await user.click(await screen.findByRole('button', { name: 'Save' }));

    await expect(asked).resolves.toBe(true);
    expect(explorerSaveFile).toHaveBeenNthCalledWith(1, ROOT, 'a.rs', 'f-a', 'A\n');
    expect(explorerSaveFile).toHaveBeenNthCalledWith(2, ROOT, 'b.rs', 'f-b', 'B\n');
    expect(buffer('a.rs')).toMatchObject({ baseFingerprint: 'g1', draft: null });
    expect(buffer('b.rs')).toMatchObject({ baseFingerprint: 'g2', draft: null });
  });

  it('stays, with the reason in a toast, when a save fails', async () => {
    const user = userEvent.setup();
    explorerSaveFile.mockResolvedValue({ ok: false, error: 'a.rs is read-only. Change its permissions to save it.' });
    dirty('a.rs', 'a\n', 'A\n');
    show();
    let settled = false;
    void ask(() => confirmLeaving(ROOT, ['a.rs']).then((proceed) => { settled = true; return proceed; }));

    await user.click(await screen.findByRole('button', { name: 'Save' }));

    await waitFor(() => expect(useToastStore.getState().toasts.map((toast) => toast.title)).toEqual(["Couldn't save a.rs"]));
    expect(screen.getByRole('dialog', { name: 'Save your changes to this file?' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Save' })).toBeEnabled();
    expect(settled).toBe(false);
    expect(buffer('a.rs')?.draft).toBe('A\n');
  });

  it('puts a conflict met while saving in front, and goes on once it is settled', async () => {
    const user = userEvent.setup();
    explorerSaveFile
      .mockResolvedValueOnce({ ok: true, data: { kind: 'conflict', fingerprint: 'f9', text: 'elsewhere\n' } })
      .mockResolvedValueOnce({ ok: true, data: { kind: 'saved', fingerprint: 'g1' } });
    dirty('a.rs', 'a\n', 'A\n');
    show();
    const asked = ask(() => confirmLeaving(ROOT, ['a.rs']));

    await user.click(await screen.findByRole('button', { name: 'Save' }));
    const conflict = await screen.findByRole('dialog', { name: 'This file changed on disk' });
    // One dialog at a time: the question behind it waits.
    expect(screen.getAllByRole('dialog')).toHaveLength(1);
    await user.click(within(conflict).getByRole('button', { name: /^Keep mine/ }));

    await expect(asked).resolves.toBe(true);
    expect(explorerSaveFile).toHaveBeenNthCalledWith(2, ROOT, 'a.rs', 'f9', 'A\n');
  });

  it('goes on to the other files when one is settled by taking the disk\'s version', async () => {
    const user = userEvent.setup();
    explorerSaveFile
      .mockResolvedValueOnce({ ok: true, data: { kind: 'conflict', fingerprint: 'f9', text: 'elsewhere\n' } })
      .mockResolvedValueOnce({ ok: true, data: { kind: 'saved', fingerprint: 'g2' } });
    dirty('a.rs', 'a\n', 'A\n', 'f-a');
    dirty('b.rs', 'b\n', 'B\n', 'f-b');
    show();
    const asked = ask(() => confirmLeaving(ROOT, ['a.rs', 'b.rs']));

    await user.click(await screen.findByRole('button', { name: 'Save' }));
    await user.click(await screen.findByRole('button', { name: /^Use the disk version/ }));

    await expect(asked).resolves.toBe(true);
    expect(explorerSaveFile).toHaveBeenCalledTimes(2);
    expect(explorerSaveFile).toHaveBeenNthCalledWith(2, ROOT, 'b.rs', 'f-b', 'B\n');
    expect(buffer('a.rs')).toMatchObject({ draft: null, baseText: 'elsewhere\n' });
    expect(buffer('b.rs')).toMatchObject({ baseFingerprint: 'g2', draft: null });
  });

  it('stops at a file whose conflict is cancelled, and keeps the person there', async () => {
    const user = userEvent.setup();
    explorerSaveFile.mockResolvedValueOnce({ ok: true, data: { kind: 'conflict', fingerprint: 'f9', text: 'elsewhere\n' } });
    dirty('a.rs', 'a\n', 'A\n', 'f-a');
    dirty('b.rs', 'b\n', 'B\n', 'f-b');
    show();
    let settled = false;
    void ask(() => confirmLeaving(ROOT, ['a.rs', 'b.rs']).then((proceed) => { settled = true; return proceed; }));

    await user.click(await screen.findByRole('button', { name: 'Save' }));
    const conflict = await screen.findByRole('dialog', { name: 'This file changed on disk' });
    await user.click(within(conflict).getByRole('button', { name: 'Cancel' }));

    await waitFor(() => expect(screen.getByRole('dialog', { name: 'Save your changes?' })).toBeInTheDocument());
    expect(explorerSaveFile).toHaveBeenCalledTimes(1);
    expect(settled).toBe(false);
    expect(buffer('a.rs')?.draft).toBe('A\n');
    expect(buffer('b.rs')?.draft).toBe('B\n');
  });

  it('is settled by the file it was asked about having none left', async () => {
    const user = userEvent.setup();
    explorerSaveFile.mockResolvedValue({ ok: true, data: { kind: 'conflict', fingerprint: 'f9', text: 'elsewhere\n' } });
    dirty('a.rs', 'a\n', 'A\n');
    show();
    const asked = ask(() => askUnsaved(ROOT, ['a.rs'], () => true));

    await user.click(await screen.findByRole('button', { name: 'Save' }));
    await user.click(await screen.findByRole('button', { name: /^Use the disk version/ }));

    // Taking the disk's version dropped the draft, so there is nothing left to lose.
    await expect(asked).resolves.toBe(true);
    expect(buffer('a.rs')).toMatchObject({ draft: null, baseText: 'elsewhere\n' });
  });
});
