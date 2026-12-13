import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { open } from '@tauri-apps/plugin-dialog';
import { act, fireEvent, render, renderHook, screen, waitFor, within } from '@testing-library/react';
import { MemoryRouter, useLocation } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';


import { chatExpandActionLabel, isChatExpanded, type ChatExpandStage } from '@/features/chat';
import { registerUnsavedWork, useExplorerStore } from '@/features/explorer/stores/explorerStore';
import { FileEditDialogs, useFileBuffer } from '@/features/file-edit';
import { useReaderStore } from '@/features/reading/stores/readerStore';
import VaultAPI from '@/lib/api';
import { useToastStore } from '@/stores/toastStore';

import { ExplorerPage } from '../ExplorerPage';

const mocks = vi.hoisted(() => ({
  resolveExplorerRoot: vi.fn(),
  index: { open: vi.fn(), close: vi.fn(), rebuild: vi.fn() },
  setSettings: { mutateAsync: vi.fn() },
  foldersList: vi.fn(),
  loadSpaces: vi.fn(),
  fetchDownloadedModels: vi.fn(),
}));

vi.mock('@tauri-apps/plugin-dialog', () => ({ open: vi.fn() }));
vi.mock('@/features/code-tangents', () => ({ useCodeTangentSurface: vi.fn() }));
vi.mock('@/features/explorer/api/queries', () => ({
  explorerFoldersQueryOptions: () => ({ queryKey: ['explorer', 'folders'], queryFn: mocks.foldersList }),
  resolveExplorerRoot: mocks.resolveExplorerRoot,
  useExplorerFolderMutations: () => ({ setSettings: mocks.setSettings }),
  useExplorerIndexCommands: () => mocks.index,
  useExplorerIndexStatus: () => null,
  useExplorerIndexStatusEvents: () => undefined,
}));
vi.mock('@/features/model/hooks/useDownloadedModels', () => ({ useDownloadedModels: () => ({ fetchDownloadedModels: mocks.fetchDownloadedModels }) }));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (select: (state: { loadSpaces: () => void; conversations: never[]; spaces: never[]; selectedSpaceId: null; activeConversationId: null; loadConversationLinkedDocuments: () => void }) => unknown) =>
    select({ loadSpaces: mocks.loadSpaces, conversations: [], spaces: [], selectedSpaceId: null, activeConversationId: null, loadConversationLinkedDocuments: vi.fn() }),
}));
vi.mock('../../hooks/useExplorerThread', () => ({ useExplorerThread: () => ({ threads: [] }) }));
vi.mock('../ExplorerChat', () => ({
  ExplorerChat: ({ expandStage = 'compact', onCycleExpand }: { expandStage?: ChatExpandStage; onCycleExpand?: () => void }) => (
    <div>
      chat column
      {onCycleExpand && (
        <button
          type="button"
          aria-pressed={isChatExpanded(expandStage) || undefined}
          data-expand-stage={expandStage}
          onClick={onCycleExpand}
        >
          {chatExpandActionLabel(expandStage)}
        </button>
      )}
    </div>
  ),
}));
vi.mock('../ExplorerFileView', () => ({ ExplorerFileView: ({ root }: { root: string }) => <div>file view of {root}</div> }));
vi.mock('../ExplorerTree', () => ({ ExplorerTree: () => <div>folder tree</div> }));
vi.mock('../ExplorerSearch', () => ({
  ExplorerSearch: ({ onActiveChange }: { onActiveChange: (active: boolean) => void }) => (
    <button type="button" onClick={() => onActiveChange(true)}>Start searching</button>
  ),
}));
vi.mock('../ExplorerStart', () => ({
  ExplorerStart: ({ opening, onChoose, onOpen }: { opening: string | null; onChoose: (path?: string) => void; onOpen: (folder: { root: string; name: string }) => void }) => (
    <div>
      <p>Opening: {opening ?? 'nothing'}</p>
      <button type="button" onClick={() => onChoose('/home')}>Choose a folder</button>
      <button type="button" onClick={() => onOpen({ root: '/notes/history', name: 'My history notes' })}>Open saved folder</button>
    </div>
  ),
}));
vi.mock('../ScopeBar', () => ({
  ScopeBar: (props: { onClose: () => void; closing: boolean; onRebuildIndex: () => void; onRetryIndex: () => void; onSettings: () => void; onToggleTree: () => void; treeHidden: boolean }) => (
    <div>
      <button type="button" onClick={props.onClose} disabled={props.closing}>Close folder</button>
      <button type="button" onClick={props.onRebuildIndex}>Rebuild index</button>
      <button type="button" onClick={props.onRetryIndex}>Retry index</button>
      <button type="button" onClick={props.onSettings}>Folder settings</button>
      <button type="button" onClick={props.onToggleTree}>{props.treeHidden ? 'Show tree' : 'Hide tree'}</button>
    </div>
  ),
}));
vi.mock('../FolderSettingsDialog', () => ({
  FolderSettingsDialog: ({ folder, onCancel, onSave }: { folder: { root: string }; onCancel: () => void; onSave: (instructions: string, spaceId: string) => Promise<boolean> }) => (
    <div role="dialog" aria-label="Folder settings">
      <p>Settings for {folder.root}</p>
      <button type="button" onClick={() => void onSave('Cite page numbers', 'history-space')}>Save settings</button>
      <button type="button" onClick={onCancel}>Cancel settings</button>
    </div>
  ),
}));

const ROOT = { root: '/notes/history', name: 'history' };
const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

function Address() {
  const location = useLocation();
  return <output aria-label="address">{location.pathname + location.search}</output>;
}

function renderPage(entry = '/explorer') {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <MemoryRouter initialEntries={[entry]}>
      <QueryClientProvider client={client}><ExplorerPage /><Address /><FileEditDialogs /></QueryClientProvider>
    </MemoryRouter>,
  );
}

const link = (root: string, path?: string, line?: string) =>
  `/explorer?${new URLSearchParams({ root, ...(path ? { path } : {}), ...(path && line ? { line } : {}) }).toString()}`;
const address = () => screen.getByRole('status', { name: 'address' }).textContent;

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useToastStore.setState({ toasts: [] });
  useExplorerStore.setState({ root: null });
  mocks.index.open.mockResolvedValue(undefined);
  mocks.index.close.mockResolvedValue(undefined);
  mocks.index.rebuild.mockResolvedValue(undefined);
  mocks.resolveExplorerRoot.mockResolvedValue({ ok: true, data: { root: '/notes/history', name: 'history' } });
  mocks.foldersList.mockResolvedValue({ home: null, folders: [{ root: '/notes/history', name: 'history' }] });
  mocks.setSettings.mutateAsync.mockResolvedValue(undefined);
});
afterEach(() => vi.restoreAllMocks());

describe('ExplorerPage without a folder', () => {
  it('loads what the chat needs and opens a picked folder', async () => {
    vi.mocked(open).mockResolvedValue('/notes/history');
    renderPage();
    expect(mocks.loadSpaces).toHaveBeenCalled();
    expect(mocks.fetchDownloadedModels).toHaveBeenCalled();
    click('Choose a folder');
    expect(open).toHaveBeenCalledWith({ directory: true, multiple: false, defaultPath: '/home' });
    expect(await screen.findByText('file view of /notes/history')).toBeInTheDocument();
    expect(mocks.resolveExplorerRoot).toHaveBeenCalledWith('/notes/history', VaultAPI);
    expect(mocks.index.open).toHaveBeenCalledWith('/notes/history', expect.any(Function));
  });

  it('does nothing when the picker is cancelled', async () => {
    vi.mocked(open).mockResolvedValue(null);
    renderPage();
    click('Choose a folder');
    await waitFor(() => expect(open).toHaveBeenCalled());
    expect(mocks.resolveExplorerRoot).not.toHaveBeenCalled();
  });

  it('keeps a saved folder’s own name and shows which folder is opening', async () => {
    let finish!: (value: unknown) => void;
    mocks.resolveExplorerRoot.mockReturnValue(new Promise((resolve) => { finish = resolve; }));
    renderPage();
    click('Open saved folder');
    expect(screen.getByText('Opening: /notes/history')).toBeInTheDocument();
    await act(async () => { finish({ ok: true, data: { root: '/notes/history', name: 'history' } }); });
    expect(useExplorerStore.getState().root).toEqual({ root: '/notes/history', name: 'My history notes' });
  });

  it('says why a folder could not be opened', async () => {
    mocks.resolveExplorerRoot.mockResolvedValue({ ok: false, error: 'Not a directory' });
    renderPage();
    click('Open saved folder');
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't open that folder", message: 'Not a directory' }]));
    expect(screen.getByText('Opening: nothing')).toBeInTheDocument();
    expect(useExplorerStore.getState().root).toBeNull();
  });
});

describe('ExplorerPage followed from a link', () => {
  beforeEach(() => useExplorerStore.setState({ root: null, openPath: null, expanded: new Set(), back: [], forward: [], highlight: null }));

  it('opens the linked folder with the linked file showing, and drops the link from the address', async () => {
    renderPage(link('/notes/history', 'src/deep/a.rs'));
    expect(await screen.findByText('file view of /notes/history')).toBeInTheDocument();
    expect(mocks.resolveExplorerRoot).toHaveBeenCalledTimes(1);
    expect(mocks.resolveExplorerRoot).toHaveBeenCalledWith('/notes/history', VaultAPI);
    expect(useExplorerStore.getState().openPath).toBe('src/deep/a.rs');
    expect(useExplorerStore.getState().expanded.has('src/deep')).toBe(true);
    await waitFor(() => expect(address()).toBe('/explorer'));
  });

  it('keeps the folder already open as it is and shows the linked file in it', async () => {
    useExplorerStore.setState({ root: ROOT, openPath: 'README.md', expanded: new Set(['docs']) });
    renderPage(link('/notes/history', 'src/a.rs'));
    await waitFor(() => expect(useExplorerStore.getState().openPath).toBe('src/a.rs'));
    expect(mocks.resolveExplorerRoot).not.toHaveBeenCalled();
    expect(useExplorerStore.getState().back).toEqual(['README.md']);
    expect(useExplorerStore.getState().expanded.has('docs')).toBe(true);
  });

  it('shows the linked file at the linked line, lit up, as a line reference in an answer would', async () => {
    renderPage(link('/notes/history', 'src/deep/a.rs', '42'));
    expect(await screen.findByText('file view of /notes/history')).toBeInTheDocument();
    const state = useExplorerStore.getState();
    expect(state.openPath).toBe('src/deep/a.rs');
    expect(state.highlight).toMatchObject({ path: 'src/deep/a.rs', range: { startLine: 42, endLine: 42 } });
    expect(state.expanded.has('src/deep')).toBe(true);
    await waitFor(() => expect(address()).toBe('/explorer'));
  });

  it('opens the file at its top when the line is not a line', async () => {
    renderPage(link('/notes/history', 'src/a.rs', '0'));
    expect(await screen.findByText('file view of /notes/history')).toBeInTheDocument();
    expect(useExplorerStore.getState().openPath).toBe('src/a.rs');
    expect(useExplorerStore.getState().highlight).toBeNull();
    await waitFor(() => expect(address()).toBe('/explorer'));
  });

  it('opens just the folder when the link names no file', async () => {
    renderPage(link('/notes/history'));
    expect(await screen.findByText('file view of /notes/history')).toBeInTheDocument();
    expect(useExplorerStore.getState().openPath).toBeNull();
    await waitFor(() => expect(address()).toBe('/explorer'));
  });

  describe('while the open folder has unsaved edits', () => {
    const OTHER = { root: '/work/other', name: 'other' };
    const answers: Array<(proceed: boolean) => void> = [];
    let unregister: () => void = () => undefined;
    const confirm = vi.fn(() => new Promise<boolean>((resolve) => { answers.push(resolve); }));

    beforeEach(() => {
      answers.length = 0;
      unregister = registerUnsavedWork({ paths: () => ['src/a.rs'], confirm });
      useExplorerStore.setState({ root: OTHER, openPath: 'src/a.rs' });
    });
    afterEach(() => unregister());

    it('asks once, and shows the linked file in the new folder only after the person goes on', async () => {
      renderPage(link('/notes/history', 'src/deep/a.rs'));
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));
      // Nothing of the link is shown while the question is open: the file would be opened in the folder it is not in.
      expect(useExplorerStore.getState()).toMatchObject({ root: OTHER, openPath: 'src/a.rs' });

      await act(async () => answers[0]?.(true));

      await waitFor(() => expect(useExplorerStore.getState().openPath).toBe('src/deep/a.rs'));
      expect(useExplorerStore.getState().root).toMatchObject({ root: '/notes/history' });
      expect(confirm).toHaveBeenCalledTimes(1);
    });

    it('leaves the open folder and its file as they are when the person chooses to stay', async () => {
      renderPage(link('/notes/history', 'src/deep/a.rs', '7'));
      await waitFor(() => expect(confirm).toHaveBeenCalledTimes(1));

      await act(async () => answers[0]?.(false));

      await waitFor(() => expect(address()).toBe('/explorer'));
      expect(useExplorerStore.getState()).toMatchObject({ root: OTHER, openPath: 'src/a.rs', highlight: null });
      expect(confirm).toHaveBeenCalledTimes(1);
    });
  });

  it('says why a linked folder could not be opened, and shows no file', async () => {
    mocks.resolveExplorerRoot.mockResolvedValue({ ok: false, error: 'Not a directory' });
    renderPage(link('/gone', 'a.rs'));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't open that folder", message: 'Not a directory' }]));
    expect(useExplorerStore.getState().root).toBeNull();
    expect(useExplorerStore.getState().openPath).toBeNull();
    await waitFor(() => expect(address()).toBe('/explorer'));
  });
});

describe('ExplorerPage with a folder open', () => {
  beforeEach(() => useExplorerStore.setState({ root: ROOT }));

  it('closes the folder once its index has closed', async () => {
    let finish!: () => void;
    mocks.index.close.mockReturnValue(new Promise<void>((resolve) => { finish = resolve; }));
    renderPage();
    click('Close folder');
    expect(screen.getByRole('button', { name: 'Close folder' })).toBeDisabled();
    expect(mocks.index.close).toHaveBeenCalledWith('/notes/history');
    await act(async () => { finish(); });
    expect(useExplorerStore.getState().root).toBeNull();
    expect(screen.getByRole('button', { name: 'Choose a folder' })).toBeInTheDocument();
  });

  describe('with unsaved edits', () => {
    const PATH = 'notes/other.md';
    let discard: () => void = () => undefined;

    // The file is not the one open: closing the folder drops every file of it.
    beforeEach(() => {
      const { result } = renderHook(() => useFileBuffer(ROOT.root, PATH));
      discard = result.current.discard;
      act(() => {
        result.current.start({ root: ROOT.root, path: PATH, text: 'one\n', fingerprint: 'f1' });
        result.current.change('two\n');
      });
    });
    afterEach(() => {
      act(() => discard());
    });

    it('asks about them before the folder is closed, and closes nothing when the person stays', async () => {
      renderPage();
      click('Close folder');

      const dialog = await screen.findByRole('dialog', { name: /Save your changes/ });
      expect(within(dialog).getByText('other.md')).toBeInTheDocument();
      expect(mocks.index.close).not.toHaveBeenCalled();
      fireEvent.click(within(dialog).getByRole('button', { name: 'Cancel' }));

      await waitFor(() => expect(screen.getByRole('button', { name: 'Close folder' })).toBeEnabled());
      expect(mocks.index.close).not.toHaveBeenCalled();
      expect(useExplorerStore.getState().root).toEqual(ROOT);
    });

    it('closes the folder once the person has discarded them', async () => {
      renderPage();
      click('Close folder');

      fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Discard' }));

      await waitFor(() => expect(useExplorerStore.getState().root).toBeNull());
      expect(mocks.index.close).toHaveBeenCalledWith('/notes/history');
    });
  });

  it('rebuilds or retries the index', () => {
    renderPage();
    click('Rebuild index');
    expect(mocks.index.rebuild).toHaveBeenLastCalledWith('/notes/history', false);
    click('Retry index');
    expect(mocks.index.rebuild).toHaveBeenLastCalledWith('/notes/history', true);
  });

  it('hides the tree from the bar or with Cmd+\\ and remembers it', () => {
    renderPage();
    const tree = screen.getByRole('complementary', { name: 'Folder tree' });
    expect(tree).not.toHaveClass('hidden');
    click('Hide tree');
    expect(tree).toHaveClass('hidden');
    expect(localStorage.getItem('explorer.treeHidden')).toBe('1');
    expect(screen.queryByRole('separator', { name: 'Resize folder tree' })).not.toBeInTheDocument();
    fireEvent.keyDown(window, { key: '\\', metaKey: true });
    expect(tree).not.toHaveClass('hidden');
    fireEvent.keyDown(window, { key: '\\', ctrlKey: true, shiftKey: true });
    expect(tree).not.toHaveClass('hidden');
    fireEvent.keyDown(window, { key: '\\', ctrlKey: true });
    expect(tree).toHaveClass('hidden');
  });

  it('hides the tree listing while a search shows its results', () => {
    renderPage();
    const listing = screen.getByText('folder tree').parentElement!;
    expect(listing).not.toHaveClass('hidden');
    click('Start searching');
    expect(listing).toHaveClass('hidden');
  });

  it('opens with saved widths and saves new ones', () => {
    localStorage.setItem('explorer.treeWidth', '300');
    localStorage.setItem('explorer.chatWidth', 'wide');
    vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} unobserve() {} });
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1600);
    renderPage();
    const tree = screen.getByRole('separator', { name: 'Resize folder tree' });
    const chat = screen.getByRole('separator', { name: 'Resize chat' });
    expect(tree).toHaveAttribute('aria-valuenow', '300');
    expect(chat).toHaveAttribute('aria-valuenow', '440');
    fireEvent.keyDown(tree, { key: 'ArrowRight' });
    expect(localStorage.getItem('explorer.treeWidth')).toBe('324');
    fireEvent.keyDown(chat, { key: 'ArrowLeft' });
    expect(localStorage.getItem('explorer.chatWidth')).toBe('464');
    fireEvent.doubleClick(tree);
    fireEvent.doubleClick(chat);
    expect(localStorage.getItem('explorer.treeWidth')).toBe('240');
    expect(localStorage.getItem('explorer.chatWidth')).toBe('440');
    vi.unstubAllGlobals();
  });

  it('keeps room for the file view in a narrow window', () => {
    const observe = vi.fn();
    const disconnect = vi.fn();
    vi.stubGlobal('ResizeObserver', class { observe = observe; disconnect = disconnect; unobserve() {} });
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(900);
    const { unmount } = renderPage();
    expect(observe).toHaveBeenCalled();
    expect(screen.getByRole('separator', { name: 'Resize chat' })).toHaveAttribute('aria-valuenow', '420');
    expect(screen.getByRole('separator', { name: 'Resize folder tree' })).toHaveAttribute('aria-valuenow', '160');
    unmount();
    expect(disconnect).toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it('opens the folder’s settings read fresh, and saves them', async () => {
    renderPage();
    click('Folder settings');
    expect(await screen.findByRole('dialog', { name: 'Folder settings' })).toHaveTextContent('Settings for /notes/history');
    click('Save settings');
    await waitFor(() => expect(mocks.setSettings.mutateAsync).toHaveBeenCalledWith({ root: '/notes/history', instructions: 'Cite page numbers', spaceId: 'history-space' }));
    expect(toasts()).toEqual([]);
    click('Cancel settings');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('reports settings that could not be saved', async () => {
    mocks.setSettings.mutateAsync.mockRejectedValue(new Error('space was archived'));
    renderPage();
    click('Folder settings');
    await screen.findByRole('dialog', { name: 'Folder settings' });
    click('Save settings');
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't save this folder's settings", message: 'space was archived' }]));
  });

  it.each([
    [() => mocks.foldersList.mockResolvedValue({ home: null, folders: [] }), 'It isn’t in Your folders yet. Try again in a moment.'],
    [() => mocks.foldersList.mockRejectedValue('list unavailable'), 'list unavailable'],
  ])('reports settings that could not be loaded (%#)', async (arrange, message) => {
    arrange();
    renderPage();
    click('Folder settings');
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't load this folder's settings", message }]));
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('mounts ReaderPane so opening a citation or source in Explorer renders the source reader and resets when the folder changes', async () => {
    renderPage();
    expect(screen.queryByLabelText('Source reader')).not.toBeInTheDocument();

    act(() => {
      useReaderStore.getState().open(
        'explorer-msg-1',
        [{
          documentId: 'doc-1',
          chunkId: 'chunk-1',
          content: 'Explorer cited snippet.',
          score: 0.9,
          fileName: 'notes.md',
          filePath: '/notes/history/notes.md',
          mimeType: 'text/markdown',
          category: 'Markdown',
          fileSizeBytes: 120,
          modifiedAt: '2026-10-01T00:00:00Z',
          citationId: 1,
        }],
        0,
      );
    });

    const dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByRole('group', { name: 'Reader window controls' })).toBeInTheDocument();
    expect(dialog).toHaveTextContent('notes.md');

    act(() => {
      useExplorerStore.setState({ root: { root: '/notes/physics', name: 'physics' } });
    });

    await waitFor(() => expect(useReaderStore.getState().session).toBeNull());
  });

  it('yields chat width when ReaderPane docks so tree + viewer (>= 320) + chat + reader stay within rowWidth', async () => {
    vi.stubGlobal('ResizeObserver', class { observe = vi.fn(); disconnect = vi.fn(); unobserve() {} });
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1728);
    localStorage.setItem('explorer.treeWidth', '240');
    localStorage.setItem('explorer.chatWidth', '700');
    useReaderStore.setState({ width: 560 });

    renderPage();
    expect(screen.getByRole('separator', { name: 'Resize chat' })).toHaveAttribute('aria-valuenow', '700');

    act(() => {
      useReaderStore.getState().open(
        'explorer-msg-1',
        [{
          documentId: 'doc-1',
          chunkId: 'chunk-1',
          content: 'Explorer cited snippet.',
          score: 0.9,
          fileName: 'notes.md',
          filePath: '/notes/history/notes.md',
          mimeType: 'text/markdown',
          category: 'Markdown',
          fileSizeBytes: 120,
          modifiedAt: '2026-10-01T00:00:00Z',
          citationId: 1,
        }],
        0,
      );
    });

    const reader = await screen.findByLabelText('Source reader');
    const readerWidth = Number.parseInt((reader as HTMLElement).style.width, 10);
    const chatWidth = Number(screen.getByRole('separator', { name: 'Resize chat' }).getAttribute('aria-valuenow'));
    const treeWidth = Number(screen.getByRole('separator', { name: 'Resize folder tree' }).getAttribute('aria-valuenow'));
    expect(readerWidth).toBeGreaterThanOrEqual(380);
    expect(chatWidth).toBeLessThan(700);
    expect(treeWidth + chatWidth + readerWidth).toBeLessThanOrEqual(1728 - 320);

    // Expanding/focusing the reader yields chat down to 320 so ExplorerFileView still keeps >= 320.
    click('Expand reader');
    await waitFor(() =>
      expect(Number(screen.getByRole('separator', { name: 'Resize chat' }).getAttribute('aria-valuenow'))).toBe(320),
    );
    const expandedReaderWidth = Number.parseInt(((await screen.findByLabelText('Source reader')) as HTMLElement).style.width, 10);
    expect(treeWidth + 320 + expandedReaderWidth).toBeLessThanOrEqual(1728 - 320);
    vi.unstubAllGlobals();
  });

  it('cycles chat through compact, half, wide, and back while preserving file view and drag-resize', () => {
    renderPage();
    const chat = screen.getByRole('region', { name: 'Chat about this folder' });
    const filePane = screen.getByRole('main', { name: 'File' }).parentElement?.parentElement;
    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(chat).not.toHaveAttribute('data-expanded');
    expect(chat).toHaveStyle({ width: '440px' });
    expect(screen.getByRole('separator', { name: 'Resize chat' })).toBeInTheDocument();
    expect(filePane).not.toHaveClass('hidden');

    // Click 1: compact -> half (50% split, file view and resize handle remain visible).
    click('Expand chat halfway');
    expect(chat).toHaveAttribute('data-expand-stage', 'half');
    expect(chat).toHaveAttribute('data-expanded', 'true');
    expect(chat).toHaveStyle({ width: '50%' });
    expect(screen.getByRole('separator', { name: 'Resize chat' })).toBeInTheDocument();
    expect(filePane).not.toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Expand chat to widescreen' })).toHaveAttribute('aria-pressed', 'true');

    // Revealing a file while halfway expanded keeps the split view at half width.
    act(() => {
      useExplorerStore.getState().reveal('src/lib.rs', { startLine: 2, endLine: 4 });
    });
    expect(chat).toHaveAttribute('data-expand-stage', 'half');

    // Click 2: half -> wide (full widescreen, file pane hidden but still mounted).
    click('Expand chat to widescreen');
    expect(chat).toHaveAttribute('data-expand-stage', 'wide');
    expect(chat).toHaveAttribute('data-expanded', 'true');
    expect(screen.queryByRole('separator', { name: 'Resize chat' })).not.toBeInTheDocument();
    expect(filePane).toHaveClass('hidden');
    expect(screen.getByText('file view of /notes/history')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Collapse chat' })).toHaveAttribute('aria-pressed', 'true');

    // Click 3: wide -> compact (restores normal docked width).
    click('Collapse chat');
    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(chat).not.toHaveAttribute('data-expanded');
    expect(chat).toHaveStyle({ width: '440px' });
    expect(filePane).not.toHaveClass('hidden');
    expect(screen.getByRole('button', { name: 'Expand chat halfway' })).not.toHaveAttribute('aria-pressed');

    // Clicking a file/line reference from widescreen chat restores the split view automatically.
    click('Expand chat halfway');
    click('Expand chat to widescreen');
    expect(chat).toHaveAttribute('data-expand-stage', 'wide');
    act(() => {
      useExplorerStore.getState().reveal('src/main.rs', { startLine: 10, endLine: 12 });
    });
    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(chat).not.toHaveAttribute('data-expanded');
    expect(filePane).not.toHaveClass('hidden');
  });

  it('sizes half stage to 50% of measured row width and exits half on split-handle resize', () => {
    const observe = vi.fn();
    const disconnect = vi.fn();
    let resizeCallback: (() => void) | undefined;
    vi.stubGlobal('ResizeObserver', class {
      constructor(cb: () => void) {
        resizeCallback = cb;
      }
      observe = observe;
      disconnect = disconnect;
    });

    renderPage();
    const chat = screen.getByRole('region', { name: 'Chat about this folder' });
    const row = chat.parentElement as HTMLElement;
    Object.defineProperty(row, 'clientWidth', { configurable: true, value: 1440 });
    act(() => {
      resizeCallback?.();
    });

    click('Expand chat halfway');
    expect(chat).toHaveAttribute('data-expand-stage', 'half');
    expect(chat).toHaveStyle({ width: '720px' });

    // Resizing the split handle from half exits half back to compact with the adjusted width.
    fireEvent.keyDown(screen.getByRole('separator', { name: 'Resize chat' }), { key: 'ArrowLeft' });
    expect(chat).toHaveAttribute('data-expand-stage', 'compact');
    expect(chat).toHaveStyle({ width: '744px' });
    vi.unstubAllGlobals();
  });
});
