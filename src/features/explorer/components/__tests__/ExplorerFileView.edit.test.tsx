import { EditorView } from '@codemirror/view';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { useExplorerStore } from '@/features/explorer/stores/explorerStore';
import { FileEditDialogs } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { createTestApi } from '@/tests/apiClient';

import { ExplorerFileView } from '../ExplorerFileView';

const h = vi.hoisted(() => ({ read: vi.fn(), save: vi.fn() }));
// Tangents on code have their own tests; here the file shows with none.
vi.mock('@/features/code-tangents', () => {
  const none: never[] = [];
  return {
    useCodeTangents: () => ({ tangents: none, isPending: false }),
    anchorProblem: () => null,
    endLine: (anchor: { startLine: number; lineCount: number }) => anchor.startLine + anchor.lineCount - 1,
    linesOf: (text: string) => text.split(/\r\n|\r|\n/),
    locateAnchor: () => null,
    AskTangentPopover: () => null,
    CodeTangentCard: () => null,
  };
});

const ROOT = '/Users/me/app';
const SOURCE = 'fn main() {\r\n    run();\r\n}\r\n';

const dto = (path: string, overrides: Partial<Wire.ExplorerFileDto> = {}): Wire.ExplorerFileDto => ({
  root: ROOT,
  path,
  text: SOURCE,
  lineCount: 3,
  sizeBytes: SOURCE.length,
  language: 'rust',
  binary: false,
  tooLarge: false,
  fingerprint: 'f1',
  ...overrides,
});

function showView() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ApiProvider client={createTestApi({ explorerReadFile: h.read, explorerSaveFile: h.save })}>
        <ExplorerFileView root={ROOT} />
        <FileEditDialogs />
      </ApiProvider>
    </QueryClientProvider>,
  );
}

const toggle = () => screen.getByRole('button', { name: /^Edit/ });
const view = () => EditorView.findFromDOM(document.querySelector<HTMLElement>('.cm-editor')!)!;
const content = () => document.querySelector('.cm-content');
const dot = () => screen.queryByRole('img', { name: 'Unsaved changes' });
const type = (text: string) => act(() => view().dispatch({ changes: { from: view().state.doc.length, insert: text } }));
const pressSave = () =>
  act(() => {
    view().contentDOM.dispatchEvent(new KeyboardEvent('keydown', { key: 's', ctrlKey: true, bubbles: true, cancelable: true }));
  });
const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

/** The file view with the text file open and Edit mode turned on. */
async function startEditing() {
  const user = userEvent.setup();
  useExplorerStore.getState().openFile('src/a.rs');
  showView();
  await waitFor(() => expect(toggle()).toBeEnabled());
  await user.click(toggle());
  await waitFor(() => expect(content()).toHaveAttribute('contenteditable', 'true'));
  return user;
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useToastStore.setState({ toasts: [] });
  useExplorerStore.setState({
    root: { root: ROOT, name: 'app' },
    expanded: new Set(),
    openPath: null,
    back: [],
    forward: [],
    selection: null,
    highlight: null,
    aliases: {},
    editing: false,
  });
  h.read.mockImplementation(async (_root: string, path: string) => ({
    ok: true,
    data:
      path === 'logo.png'
        ? dto(path, { binary: true, text: null, fingerprint: null, language: null })
        : path === 'latin1.txt'
          ? dto(path, { fingerprint: null })
          : dto(path),
  }));
  h.save.mockResolvedValue({ ok: true, data: { kind: 'saved', fingerprint: 'f2' } });
});

describe('Edit on the file header', () => {
  it('is off, with the reason on hover, for a file that cannot be edited', async () => {
    useExplorerStore.getState().openFile('logo.png');
    showView();

    // While the file opens the toggle is off for that reason; then for the file's own.
    await waitFor(() => expect(toggle().closest('span')).toHaveAttribute('title', "Binary files can't be edited."));
    expect(toggle()).toBeDisabled();

    useExplorerStore.getState().openFile('latin1.txt');
    await waitFor(() => expect(toggle().closest('span')).toHaveAttribute('title', expect.stringContaining('UTF-8')));
    expect(toggle()).toBeDisabled();
  });

  it('is off while the file is still being opened', () => {
    h.read.mockReturnValue(new Promise(() => undefined));
    useExplorerStore.getState().openFile('src/a.rs');
    showView();

    expect(toggle()).toBeDisabled();
    expect(toggle().closest('span')).toHaveAttribute('title', 'Opening…');
  });

  it('turns the viewer into an editor on a fresh read, and back into a viewer', async () => {
    const user = await startEditing();

    expect(toggle()).toHaveAttribute('aria-pressed', 'true');
    // The viewer read the file once, and Edit read it again to start from.
    expect(h.read).toHaveBeenCalledTimes(2);
    expect(view().state.doc.toString()).toBe('fn main() {\n    run();\n}\n');

    await user.click(toggle());

    await waitFor(() => expect(content()).toHaveAttribute('contenteditable', 'false'));
    expect(toggle()).toHaveAttribute('aria-pressed', 'false');
  });

  it('is turned on and off with ⌘E, except in a field being typed in', async () => {
    useExplorerStore.getState().openFile('src/a.rs');
    showView();
    await waitFor(() => expect(toggle()).toBeEnabled());
    const composer = document.body.appendChild(document.createElement('textarea'));

    fireEvent.keyDown(composer, { key: 'e', ctrlKey: true });
    expect(useExplorerStore.getState().editing).toBe(false);

    fireEvent.keyDown(document.body, { key: 'e', ctrlKey: true });
    await waitFor(() => expect(content()).toHaveAttribute('contenteditable', 'true'));
    expect(useExplorerStore.getState().editing).toBe(true);

    fireEvent.keyDown(document.body, { key: 'e', ctrlKey: true });
    await waitFor(() => expect(content()).toHaveAttribute('contenteditable', 'false'));
    expect(useExplorerStore.getState().editing).toBe(false);
    composer.remove();
  });

  it('leaves ⌘E to a field drawn inside the editor, such as a tangent being asked under a line', async () => {
    await startEditing();
    const field = document.querySelector('.cm-editor')!.appendChild(document.createElement('textarea'));

    fireEvent.keyDown(field, { key: 'e', ctrlKey: true });

    expect(useExplorerStore.getState().editing).toBe(true);
    field.remove();
  });

  it('steps back and forward with ⌘[ and ⌘], except in a dialog that is open', async () => {
    useExplorerStore.setState({ openPath: 'src/b.rs', back: ['src/a.rs'], forward: [] });
    showView();
    const dialog = document.body.appendChild(document.createElement('div'));
    dialog.setAttribute('role', 'dialog');
    const choice = dialog.appendChild(document.createElement('button'));

    fireEvent.keyDown(choice, { key: '[', ctrlKey: true });
    expect(useExplorerStore.getState().openPath).toBe('src/b.rs');

    fireEvent.keyDown(document.body, { key: '[', ctrlKey: true });
    await waitFor(() => expect(useExplorerStore.getState().openPath).toBe('src/a.rs'));
    fireEvent.keyDown(choice, { key: ']', ctrlKey: true });
    expect(useExplorerStore.getState().openPath).toBe('src/a.rs');
    fireEvent.keyDown(document.body, { key: ']', ctrlKey: true });
    await waitFor(() => expect(useExplorerStore.getState().openPath).toBe('src/b.rs'));
    dialog.remove();
  });

  it('does nothing for ⌘E when there is no file to edit', () => {
    showView();

    fireEvent.keyDown(document.body, { key: 'e', ctrlKey: true });

    expect(useExplorerStore.getState().editing).toBe(false);
  });

  it('says why in a toast, and goes back to reading, when the fresh read finds the file cannot be edited', async () => {
    const user = userEvent.setup();
    useExplorerStore.getState().openFile('src/a.rs');
    showView();
    await waitFor(() => expect(toggle()).toBeEnabled());
    // It became binary between the viewer's read and Edit's.
    h.read.mockResolvedValue({ ok: true, data: dto('src/a.rs', { binary: true, text: null, fingerprint: null }) });

    await user.click(toggle());

    await waitFor(() => expect(toasts()).toEqual([{ title: "This file can't be edited", message: "Binary files can't be edited." }]));
    expect(useExplorerStore.getState().editing).toBe(false);
  });
});

describe('Editing in the file view', () => {
  it('shows a dot while there are unsaved changes, and saves them with ⌘S against the version the editor started from', async () => {
    await startEditing();
    expect(dot()).not.toBeInTheDocument();

    type('// more\n');
    await waitFor(() => expect(dot()).toBeInTheDocument());
    pressSave();

    await waitFor(() => expect(h.save).toHaveBeenCalledWith(ROOT, 'src/a.rs', 'f1', 'fn main() {\n    run();\n}\n// more\n'));
    await waitFor(() => expect(dot()).not.toBeInTheDocument());
    // What the viewer shows is read again, so the file reads as it was written.
    await waitFor(() => expect(h.read.mock.calls.length).toBeGreaterThanOrEqual(3));
    // The editor itself was not rebuilt by the save.
    expect(view().state.doc.toString()).toBe('fn main() {\n    run();\n}\n// more\n');
  });

  it('says why in a toast when a save fails, and keeps the dot', async () => {
    h.save.mockResolvedValue({ ok: false, error: 'a.rs is read-only. Change its permissions to save it.' });
    await startEditing();
    type('x');
    await waitFor(() => expect(dot()).toBeInTheDocument());

    pressSave();

    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't save a.rs", message: 'a.rs is read-only. Change its permissions to save it.' }]));
    expect(dot()).toBeInTheDocument();
  });

  it('asks before Edit mode is turned off with unsaved changes, and stays editing when the person does', async () => {
    const user = await startEditing();
    type('x');
    await waitFor(() => expect(dot()).toBeInTheDocument());

    await user.click(toggle());
    const dialog = await screen.findByRole('dialog', { name: 'Save your changes to this file?' });
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));

    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
    expect(toggle()).toHaveAttribute('aria-pressed', 'true');
    expect(content()).toHaveAttribute('contenteditable', 'true');
    expect(dot()).toBeInTheDocument();
  });

  it('turns Edit mode off on Discard, and the viewer shows the file as it is on disk', async () => {
    const user = await startEditing();
    type('x');
    await waitFor(() => expect(dot()).toBeInTheDocument());

    await user.click(toggle());
    await user.click(await screen.findByRole('button', { name: 'Discard' }));

    await waitFor(() => expect(content()).toHaveAttribute('contenteditable', 'false'));
    expect(view().state.doc.toString()).toBe('fn main() {\n    run();\n}\n');
    expect(dot()).not.toBeInTheDocument();
    expect(h.save).not.toHaveBeenCalled();
  });

  it('asks before another file is opened, and opens it once the person has saved or discarded', async () => {
    const user = await startEditing();
    type('x');
    await waitFor(() => expect(dot()).toBeInTheDocument());

    act(() => useExplorerStore.getState().openFile('src/b.rs'));
    expect(useExplorerStore.getState().openPath).toBe('src/a.rs');
    await user.click(await screen.findByRole('button', { name: 'Save' }));

    await waitFor(() => expect(useExplorerStore.getState().openPath).toBe('src/b.rs'));
    expect(h.save).toHaveBeenCalledWith(ROOT, 'src/a.rs', 'f1', 'fn main() {\n    run();\n}\nx');
  });

  it('asks about what was typed a moment ago, before the editor has reported it', async () => {
    await startEditing();

    type('x');
    act(() => useExplorerStore.getState().openFile('src/b.rs'));

    expect(await screen.findByRole('dialog', { name: 'Save your changes to this file?' })).toBeInTheDocument();
    expect(useExplorerStore.getState().openPath).toBe('src/a.rs');
  });
});
