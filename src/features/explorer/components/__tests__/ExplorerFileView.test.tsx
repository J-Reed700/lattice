import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useExplorerStore } from '@/features/explorer/stores/explorerStore';

import { ExplorerFileView } from '../ExplorerFileView';

const mocks = vi.hoisted(() => ({ read: vi.fn(), locate: vi.fn() }));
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
vi.mock('@/lib/api', () => {
  const mockApi = { explorerReadFile: mocks.read, explorerLocateFile: mocks.locate };
  return { VaultAPI: mockApi, default: mockApi };
});

const ROOT = '/Users/me/MusicVST';
const FILES: Record<string, string> = {
  'contracts/effect_api.hpp': '#pragma once\nstruct Effect {};\n',
  'src/util.hpp': '// one\n',
  'modules/engine/util.hpp': '// two\n',
  'src-tauri/src/infrastructure/crash/mod.rs': Array.from({ length: 80 }, (_, index) => `// crash line ${index + 1}\n`).join(''),
};

function showView() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}><ExplorerFileView root={ROOT} /></QueryClientProvider>);
}

describe('a cited path that is not a file', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    useExplorerStore.setState({ expanded: new Set(), openPath: null, back: [], forward: [], selection: null, highlight: null, aliases: {}, wrap: true });
    mocks.read.mockImplementation(async (_root: string, path: string) => {
      const text = FILES[path];
      return text === undefined
        ? { ok: false, error: `Not found: No such file or folder: ${path}` }
        : { ok: true, data: { path, text, language: 'cpp', lineCount: text.split('\n').length - 1, sizeBytes: text.length, binary: false, tooLarge: false } };
    });
  });

  it('opens the one file it can mean, at the same lines', async () => {
    mocks.locate.mockResolvedValue({ ok: true, data: ['contracts/effect_api.hpp'] });
    useExplorerStore.getState().openFile('src/main.cpp');
    useExplorerStore.getState().reveal('effect_api.hpp', { startLine: 2, endLine: 2 });
    showView();

    await waitFor(() => expect(useExplorerStore.getState().openPath).toBe('contracts/effect_api.hpp'));
    const state = useExplorerStore.getState();
    expect(state.highlight).toMatchObject({ path: 'contracts/effect_api.hpp', range: { startLine: 2, endLine: 2 } });
    expect(state.expanded.has('contracts')).toBe(true);
    // Back goes to the file before the link, not to the path that was never there.
    expect(state.back).toEqual(['src/main.cpp']);
    expect(mocks.locate).toHaveBeenCalledWith(ROOT, 'effect_api.hpp');
  });

  it('opens the same link again without looking for it again', async () => {
    mocks.locate.mockResolvedValue({ ok: true, data: ['contracts/effect_api.hpp'] });
    useExplorerStore.getState().reveal('effect_api.hpp', { startLine: 2, endLine: 2 });
    showView();
    await waitFor(() => expect(useExplorerStore.getState().openPath).toBe('contracts/effect_api.hpp'));

    useExplorerStore.getState().openFile('src/util.hpp');
    useExplorerStore.getState().reveal('effect_api.hpp', { startLine: 1, endLine: 1 });

    const state = useExplorerStore.getState();
    expect(state.openPath).toBe('contracts/effect_api.hpp');
    expect(state.highlight).toMatchObject({ path: 'contracts/effect_api.hpp', range: { startLine: 1, endLine: 1 } });
    expect(state.back).toEqual(['contracts/effect_api.hpp', 'src/util.hpp']);
    expect(await screen.findByText('struct Effect {};')).toBeInTheDocument();
    expect(mocks.locate).toHaveBeenCalledTimes(1);
    expect(mocks.read.mock.calls.filter(([, path]) => path === 'effect_api.hpp')).toHaveLength(1);
    expect(mocks.read.mock.calls.filter(([, path]) => path === 'contracts/effect_api.hpp')).toHaveLength(1);
  });

  it('opens an abbreviated crash reference at the cited line without a picker', async () => {
    const resolved = 'src-tauri/src/infrastructure/crash/mod.rs';
    mocks.locate.mockResolvedValue({ ok: true, data: [resolved] });
    useExplorerStore.getState().openFile('src/util.hpp');
    useExplorerStore.getState().reveal('crash/mod.rs', { startLine: 57, endLine: 59 });
    showView();

    await waitFor(() => expect(useExplorerStore.getState().openPath).toBe(resolved));
    expect(useExplorerStore.getState().highlight).toMatchObject({ path: resolved, range: { startLine: 57, endLine: 59 } });
    expect(useExplorerStore.getState().back).toEqual(['src/util.hpp']);
    expect(screen.queryByText(/Choose one:/)).not.toBeInTheDocument();
    expect(await screen.findByText('// crash line 57')).toBeInTheDocument();
    expect(mocks.locate).toHaveBeenCalledWith(ROOT, 'crash/mod.rs');
  });

  it('asks which file when the name fits several', async () => {
    const user = userEvent.setup();
    mocks.locate.mockResolvedValue({ ok: true, data: ['src/util.hpp', 'modules/engine/util.hpp'] });
    useExplorerStore.getState().reveal('util.hpp', { startLine: 1, endLine: 1 });
    showView();

    expect(await screen.findByText(/More than one file matches/)).toBeInTheDocument();
    expect(useExplorerStore.getState().openPath).toBe('util.hpp');
    await user.click(screen.getByRole('button', { name: 'modules/engine/util.hpp' }));
    expect(useExplorerStore.getState().openPath).toBe('modules/engine/util.hpp');
    expect(useExplorerStore.getState().highlight?.path).toBe('modules/engine/util.hpp');

    // The pick stands for the next link to the same name.
    useExplorerStore.getState().openFile('src/util.hpp');
    useExplorerStore.getState().reveal('util.hpp', { startLine: 1, endLine: 1 });
    expect(useExplorerStore.getState().openPath).toBe('modules/engine/util.hpp');
    expect(mocks.locate).toHaveBeenCalledTimes(1);
  });

  it('says so when nothing in the folder matches the path', async () => {
    mocks.locate.mockResolvedValue({ ok: true, data: [] });
    useExplorerStore.getState().openFile('missing.cpp');
    showView();

    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Not found: No such file or folder: missing.cpp No file in this folder matches that path.'
    );
  });

  it('shows lookup failures without claiming there are no matching files', async () => {
    mocks.locate.mockResolvedValue({ ok: false, error: "File lookup reached this folder's search limit. Use a more complete path." });
    useExplorerStore.getState().reveal('crash/mod.rs', { startLine: 57, endLine: 57 });
    showView();

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent('search limit');
    expect(alert).not.toHaveTextContent('No file');
    expect(useExplorerStore.getState().openPath).toBe('crash/mod.rs');
  });

  it('wraps lines in the file view by default and toggles wrapping from the header or Alt+Z', async () => {
    const user = userEvent.setup();
    useExplorerStore.getState().openFile('contracts/effect_api.hpp');
    showView();

    const editorContent = await screen.findByRole('textbox', { name: 'Contents of contracts/effect_api.hpp' });
    expect(editorContent).toHaveTextContent('struct Effect {};');
    const wrapButton = screen.getByRole('button', { name: 'Wrap lines' });
    const content = () => document.querySelector('.cm-content')!;

    expect(wrapButton).toHaveAttribute('aria-pressed', 'true');
    expect(content()).toHaveClass('cm-lineWrapping');

    await user.click(wrapButton);
    expect(wrapButton).toHaveAttribute('aria-pressed', 'false');
    expect(content()).not.toHaveClass('cm-lineWrapping');
    expect(localStorage.getItem('explorer.wrap')).toBe('false');

    // Alt+Z in an external field (like the chat composer) is ignored; Alt+Z in the file view toggles wrap back on.
    const composer = document.body.appendChild(document.createElement('textarea'));
    fireEvent.keyDown(composer, { key: 'z', code: 'KeyZ', altKey: true });
    expect(content()).not.toHaveClass('cm-lineWrapping');
    composer.remove();

    fireEvent.keyDown(content(), { key: 'Ω', code: 'KeyZ', altKey: true });
    expect(wrapButton).toHaveAttribute('aria-pressed', 'true');
    expect(content()).toHaveClass('cm-lineWrapping');
    expect(localStorage.getItem('explorer.wrap')).toBe('true');
  });
});
