import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { useExplorerStore } from '@/features/explorer/stores/explorerStore';
import type * as Wire from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';

import { ExplorerFileView } from '../ExplorerFileView';

const h = vi.hoisted(() => ({
  read: vi.fn(),
  locate: vi.fn(),
  readExplorerBytes: vi.fn(),
  readLibraryBytes: vi.fn(),
}));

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

vi.mock('@/features/reading/components/viewers/MarkdownViewer', () => ({
  MarkdownViewer: ({ content }: { content: string }) => <div data-testid="markdown-preview">{content}</div>,
}));

vi.mock('@/features/reading/components/viewers/PDFViewer', () => ({
  PDFViewer: ({
    filePath,
    title,
    loadBytes,
  }: {
    filePath: string;
    title?: string;
    loadBytes?: () => Promise<unknown>;
  }) => {
    void loadBytes?.();
    return <div data-testid="pdf-preview" data-path={filePath} data-title={title ?? ''} />;
  },
}));

vi.mock('@/features/reading/components/viewers/DocxViewer', () => ({
  DocxViewer: ({
    filePath,
    title,
    loadBytes,
  }: {
    filePath: string;
    title?: string;
    loadBytes?: () => Promise<unknown>;
  }) => {
    void loadBytes?.();
    return <div data-testid="docx-preview" data-path={filePath} data-title={title ?? ''} />;
  },
}));

const ROOT = '/Users/me/notes';

const fileDto = (path: string, overrides: Partial<Wire.ExplorerFileDto> = {}): Wire.ExplorerFileDto => ({
  root: ROOT,
  path,
  text: null,
  lineCount: 0,
  sizeBytes: 128,
  language: null,
  binary: false,
  tooLarge: false,
  fingerprint: 'fp1',
  ...overrides,
});

function showView() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <ApiProvider
        client={createTestApi({
          explorerReadFile: h.read,
          explorerLocateFile: h.locate,
          explorerReadFileBytes: h.readExplorerBytes,
          readFileBytes: h.readLibraryBytes,
        })}
      >
        <ExplorerFileView root={ROOT} />
      </ApiProvider>
    </QueryClientProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  useExplorerStore.setState({
    root: { root: ROOT, name: 'notes' },
    expanded: new Set(),
    openPath: null,
    back: [],
    forward: [],
    selection: null,
    highlight: null,
    aliases: {},
    editing: false,
    wrap: true,
  });
});

describe('ExplorerFileView rich document preview', () => {
  it('defaults markdown files to Source and toggles cleanly to Preview and back', async () => {
    const user = userEvent.setup();
    const md = '# Research notes\n\nKey findings here.\n';
    h.read.mockResolvedValue({
      ok: true,
      data: fileDto('docs/notes.md', { text: md, lineCount: 3, sizeBytes: md.length, language: 'markdown' }),
    });
    useExplorerStore.getState().openFile('docs/notes.md');
    showView();

    expect(await screen.findByRole('textbox', { name: 'Contents of docs/notes.md' })).toBeInTheDocument();
    const sourceBtn = screen.getByRole('button', { name: 'Source' });
    const previewBtn = screen.getByRole('button', { name: 'Preview' });
    expect(sourceBtn).toHaveAttribute('aria-pressed', 'true');
    expect(previewBtn).toHaveAttribute('aria-pressed', 'false');

    await user.click(previewBtn);
    expect(await screen.findByTestId('markdown-preview')).toHaveTextContent('# Research notes');
    expect(previewBtn).toHaveAttribute('aria-pressed', 'true');
    expect(screen.queryByRole('button', { name: 'Wrap lines' })).not.toBeInTheDocument();

    // Revealing a cited line returns to Source so the highlighted lines are visible.
    act(() => {
      useExplorerStore.getState().reveal('docs/notes.md', { startLine: 1, endLine: 1 });
    });
    expect(await screen.findByRole('textbox', { name: 'Contents of docs/notes.md' })).toBeInTheDocument();
    expect(sourceBtn).toHaveAttribute('aria-pressed', 'true');
  });

  it('exits Preview when Edit mode is turned on for a markdown file', async () => {
    const user = userEvent.setup();
    const md = '# Draft\n';
    h.read.mockResolvedValue({
      ok: true,
      data: fileDto('draft.md', { text: md, lineCount: 1, sizeBytes: md.length, language: 'markdown' }),
    });
    useExplorerStore.getState().openFile('draft.md');
    showView();

    await screen.findByRole('textbox', { name: 'Contents of draft.md' });
    await user.click(screen.getByRole('button', { name: 'Preview' }));
    expect(await screen.findByTestId('markdown-preview')).toBeInTheDocument();

    await user.click(screen.getByRole('button', { name: /^Edit/ }));
    await waitFor(() => expect(document.querySelector('.cm-content')).toHaveAttribute('contenteditable', 'true'));
    expect(screen.queryByRole('group', { name: 'View mode' })).not.toBeInTheDocument();
  });

  it('previews sanitized SVG files when switched to Preview', async () => {
    const user = userEvent.setup();
    const svg = '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><circle cx="5" cy="5" r="4" /></svg>';
    h.read.mockResolvedValue({
      ok: true,
      data: fileDto('diagram.svg', { text: svg, lineCount: 1, sizeBytes: svg.length, language: 'xml' }),
    });
    useExplorerStore.getState().openFile('diagram.svg');
    showView();

    await screen.findByRole('textbox', { name: 'Contents of diagram.svg' });
    await user.click(screen.getByRole('button', { name: 'Preview' }));

    const img = await screen.findByRole('img', { name: 'diagram.svg' });
    const src = img.getAttribute('src') ?? '';
    expect(src).toMatch(/^data:image\/svg\+xml;charset=utf-8,/);
    expect(decodeURIComponent(src)).not.toContain('<script');
    expect(decodeURIComponent(src)).toContain('<circle');
  });

  it('previews binary raster images via root-scoped explorerReadFileBytes and falls back gracefully when unreadable', async () => {
    h.read.mockResolvedValue({
      ok: true,
      data: fileDto('media/chart.png', { binary: true, text: null, fingerprint: null, sizeBytes: 2048 }),
    });
    h.readExplorerBytes.mockResolvedValueOnce({ ok: true, data: new Uint8Array([0x89, 0x50, 0x4e, 0x47]) });
    useExplorerStore.getState().openFile('media/chart.png');
    const first = showView();

    const img = await screen.findByRole('img', { name: 'chart.png' });
    expect(img).toHaveAttribute('src', 'data:image/png;base64,iVBORw==');
    expect(h.readExplorerBytes).toHaveBeenCalledWith(ROOT, 'media/chart.png');
    expect(h.readLibraryBytes).not.toHaveBeenCalled();
    first.unmount();

    h.readExplorerBytes.mockResolvedValueOnce({ ok: false, error: 'Access denied' });
    showView();
    expect(await screen.findByText('Preview unavailable for this image.')).toBeInTheDocument();
  });

  it('previews PDF and DOCX files with Explorer root-scoped loader and leaves unknown binaries as a binary card', async () => {
    h.read.mockImplementation(async (_root: string, path: string) => ({
      ok: true,
      data: fileDto(path, { binary: true, text: null, fingerprint: null, sizeBytes: 4096 }),
    }));
    h.readExplorerBytes.mockResolvedValue({ ok: true, data: new Uint8Array([1, 2, 3]) });
    useExplorerStore.getState().openFile('papers/brief.pdf');
    showView();

    const pdf = await screen.findByTestId('pdf-preview');
    expect(pdf).toHaveAttribute('data-path', `${ROOT}/papers/brief.pdf`);
    expect(pdf).toHaveAttribute('data-title', 'brief.pdf');
    expect(h.readExplorerBytes).toHaveBeenCalledWith(ROOT, 'papers/brief.pdf');

    act(() => {
      useExplorerStore.getState().openFile('legal/contract.docx');
    });
    const docx = await screen.findByTestId('docx-preview');
    expect(docx).toHaveAttribute('data-path', `${ROOT}/legal/contract.docx`);
    expect(docx).toHaveAttribute('data-title', 'contract.docx');
    expect(h.readExplorerBytes).toHaveBeenCalledWith(ROOT, 'legal/contract.docx');
    expect(h.readLibraryBytes).not.toHaveBeenCalled();

    h.readExplorerBytes.mockClear();
    act(() => {
      useExplorerStore.getState().openFile('archive/data.bin');
    });
    expect(await screen.findByText('This is a binary file.')).toBeInTheDocument();
    expect(h.readExplorerBytes).not.toHaveBeenCalled();
  });
});
