import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { Dialog } from '@/components/ui/dialog';
import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { SourceReaderBody } from '@/features/reading/components/SourceReaderBody';
import { ImageViewer } from '@/features/reading/components/viewers/ImageViewer';
import type { PassageLocator, SourceWithMetadata } from '@/types/conversation';

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  corpusReadEntry: vi.fn(),
  corpusReadEntryBytes: vi.fn(),
  corpusRevealEntry: vi.fn(),
  readFileContent: vi.fn(),
  savedWebArticle: vi.fn(),
  selection: { text: '', rect: null as DOMRect | null },
}));

vi.mock('react-router', () => ({
  useNavigate: () => mocks.navigate,
}));
vi.mock('@/shared/conversations/conversationsStore', () => ({
  useConversationsStore: (selector: (_state: unknown) => unknown) =>
    selector({
      activeConversationId: null,
      conversations: [],
      spaces: [],
      selectedSpaceId: null,
      loadConversationLinkedDocuments: vi.fn(),
    }),
}));
vi.mock('@/features/reading', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/features/reading')>();
  return {
    ...actual,
    PassageHighlighter: ({ children }: { children: React.ReactNode }) => <>{children}</>,
    useTextSelection: () => mocks.selection,
  };
});
vi.mock('@/features/reading/snapshot/api', () => ({
  getWebPageSnapshot: vi.fn().mockResolvedValue(null),
  captureWebPageSnapshot: vi.fn(),
  listWebPageSnapshots: vi.fn(),
}));
vi.mock('@/features/reading/components/JournalCapturePreview', () => ({ JournalCapturePreview: () => null }));
vi.mock('@/features/reading/components/viewers/TextViewer', () => ({
  TextViewer: ({ content }: { content: string }) => <div data-testid="corpus-text">{content}</div>,
}));

async function readBlobText(blob: Blob): Promise<string> {
  if (typeof blob.text === 'function') {
    return blob.text();
  }
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result ?? ''));
    reader.onerror = () => reject(reader.error ?? new Error('Failed to read Blob'));
    reader.readAsText(blob);
  });
}

function makeApi(): ApiClient {
  return {
    corpusReadEntry: mocks.corpusReadEntry,
    corpusReadEntryBytes: mocks.corpusReadEntryBytes,
    corpusRevealEntry: mocks.corpusRevealEntry,
    readFileContent: mocks.readFileContent,
    savedWebArticle: mocks.savedWebArticle,
  } as unknown as ApiClient;
}

const makeCorpusSource = (overrides: Partial<SourceWithMetadata> = {}): SourceWithMetadata => ({
  documentId: 'corpus:explorer:abc:src/lib.rs',
  chunkId: 'corpus:explorer:abc:src/lib.rs#L12',
  fileName: 'lib.rs',
  filePath: '/Users/ada/repo/src/lib.rs',
  mimeType: 'text/plain',
  category: 'rust',
  content: '',
  score: 1,
  fileSizeBytes: 512,
  modifiedAt: '2026-12-10T00:00:00.000Z',
  corpusRef: {
    sourceId: 'explorer:abc',
    entryPath: 'src/lib.rs',
    rootPath: '/Users/ada/repo',
    line: 12,
    canOpenInExplorer: true,
    canRevealInFileManager: true,
  },
  ...overrides,
});

function renderReader(
  source: SourceWithMetadata,
  extra: Partial<React.ComponentProps<typeof SourceReaderBody>> = {},
) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onClose = vi.fn();
  render(
    <ApiProvider client={makeApi()}>
      <QueryClientProvider client={client}>
        <Dialog open>
          <SourceReaderBody presentation="dialog" source={source} onClose={onClose} {...extra} />
        </Dialog>
      </QueryClientProvider>
    </ApiProvider>,
  );
  return { onClose };
}

describe('SourceReaderBody with corpusRef', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.selection = { text: '', rect: null };
  });

  it('reads text via corpusReadEntry instead of readFileContent and navigates to Explorer at line', async () => {
    mocks.corpusReadEntry.mockResolvedValue({
      ok: true,
      data: {
        sourceId: 'explorer:abc',
        path: 'src/lib.rs',
        name: 'lib.rs',
        mimeType: 'text/plain',
        language: 'rust',
        sizeBytes: 512,
        modifiedAt: null,
        text: 'pub fn hello() {}',
        lineCount: 1,
        binary: false,
        tooLarge: false,
        maxTextBytes: 2 * 1024 * 1024,
        rootPath: '/Users/ada/repo',
      },
    });
    mocks.corpusRevealEntry.mockResolvedValue({ ok: true, data: null });

    const { onClose } = renderReader(makeCorpusSource());

    await waitFor(() => {
      expect(screen.getByTestId('corpus-text')).toHaveTextContent('pub fn hello() {}');
    });
    expect(mocks.corpusReadEntry).toHaveBeenCalledWith('explorer:abc', 'src/lib.rs');
    expect(mocks.readFileContent).not.toHaveBeenCalled();
    expect(mocks.savedWebArticle).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: /Reveal in Finder|Show in/i }));
    await waitFor(() => {
      expect(mocks.corpusRevealEntry).toHaveBeenCalledWith('explorer:abc', 'src/lib.rs');
    });

    fireEvent.click(screen.getByRole('button', { name: 'Open in Explorer' }));
    expect(mocks.navigate).toHaveBeenCalledWith(
      '/explorer?root=%2FUsers%2Fada%2Frepo&path=src%2Flib.rs&line=12',
    );
    expect(onClose).toHaveBeenCalledOnce();
  });

  it('hides Ask about and Save as reference for corpus workspace files in both selection toolbar and citation rail', async () => {
    mocks.selection = {
      text: 'pub fn hello() {}',
      rect: {
        top: 80,
        left: 20,
        width: 120,
        height: 20,
        right: 140,
        bottom: 100,
        x: 20,
        y: 80,
        toJSON: () => ({}),
      } as DOMRect,
    };
    mocks.corpusReadEntry.mockResolvedValueOnce({
      ok: true,
      data: {
        sourceId: 'explorer:abc',
        path: 'src/lib.rs',
        name: 'lib.rs',
        mimeType: 'text/plain',
        language: 'rust',
        sizeBytes: 512,
        modifiedAt: null,
        text: 'pub fn hello() {}',
        lineCount: 1,
        binary: false,
        tooLarge: false,
        maxTextBytes: 2 * 1024 * 1024,
        rootPath: '/Users/ada/repo',
      },
    });

    const locator: PassageLocator = {
      chunkId: 'corpus:explorer:abc:src/lib.rs#L12',
      text: 'pub fn hello() {}',
    };
    renderReader(makeCorpusSource(), { initialLocator: locator });

    await waitFor(() => {
      expect(screen.getByTestId('corpus-text')).toHaveTextContent('pub fn hello() {}');
    });

    // Both SelectionToolbar and CitationRail mounted (each exposes Add to journal),
    // while Reference and Ask about are completely hidden for corpus entries.
    expect(screen.getAllByRole('button', { name: 'Add to journal' }).length).toBeGreaterThanOrEqual(2);
    expect(screen.queryByRole('button', { name: /Reference/i })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Ask about/i })).not.toBeInTheDocument();
  });

  it('surfaces tooLarge corpus text responses with the provider maxTextBytes preview limit message', async () => {
    const threeMb = 3 * 1024 * 1024;
    const oneMb = 1 * 1024 * 1024;
    mocks.corpusReadEntry.mockResolvedValueOnce({
      ok: true,
      data: {
        sourceId: 'explorer:abc',
        path: 'assets/dump.txt',
        name: 'dump.txt',
        mimeType: 'text/plain',
        language: null,
        sizeBytes: threeMb,
        modifiedAt: null,
        text: null,
        lineCount: null,
        binary: false,
        tooLarge: true,
        maxTextBytes: oneMb,
        rootPath: '/Users/ada/repo',
      },
    });

    renderReader(makeCorpusSource({ fileName: 'dump.txt', fileSizeBytes: threeMb }));
    await waitFor(() => {
      expect(screen.getByText('File too large to preview')).toBeInTheDocument();
    });
    expect(
      screen.getByText('This file is 3 MB. Preview limit is 1 MB.'),
    ).toBeInTheDocument();
  });

  it('surfaces binary corpus entries without crashing', async () => {
    mocks.corpusReadEntry.mockResolvedValueOnce({
      ok: true,
      data: {
        sourceId: 'explorer:abc',
        path: 'bin/tool.wasm',
        name: 'tool.wasm',
        mimeType: 'application/octet-stream',
        language: null,
        sizeBytes: 4096,
        modifiedAt: null,
        text: null,
        lineCount: null,
        binary: true,
        tooLarge: false,
        maxTextBytes: 2 * 1024 * 1024,
        rootPath: '/Users/ada/repo',
      },
    });

    renderReader(makeCorpusSource({ fileName: 'tool.wasm', mimeType: 'application/octet-stream' }));
    await waitFor(() => {
      expect(screen.getByText('Binary file cannot be previewed as text')).toBeInTheDocument();
    });
  });
});

describe('ImageViewer with corpusRef', () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it('loads corpus SVG bytes via corpusReadEntryBytes, sanitizes scripts/handlers, and revokes object URL on unmount', async () => {
    const svg =
      '<svg xmlns="http://www.w3.org/2000/svg" onload="alert(2)"><script>alert(1)</script><circle r="5" onerror="alert(3)"/></svg>';
    mocks.corpusReadEntryBytes.mockResolvedValueOnce({
      ok: true,
      data: new TextEncoder().encode(svg),
    });

    let createdBlob: Blob | null = null;
    const createSpy = vi.spyOn(URL, 'createObjectURL').mockImplementation((blob) => {
      createdBlob = blob as Blob;
      return 'blob:corpus-svg';
    });
    const revokeSpy = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});

    const { unmount } = render(
      <ApiProvider client={makeApi()}>
        <ImageViewer
          filePath="/Users/ada/repo/logo.svg"
          mimeType="image/svg+xml"
          corpusRef={{ sourceId: 'explorer:abc', entryPath: 'logo.svg' }}
        />
      </ApiProvider>,
    );

    const img = await screen.findByRole('img', { name: 'Preview' });
    expect(img).toHaveAttribute('src', 'blob:corpus-svg');
    expect(mocks.corpusReadEntryBytes).toHaveBeenCalledWith('explorer:abc', 'logo.svg');
    expect(createdBlob).not.toBeNull();
    expect(createdBlob!.type).toBe('image/svg+xml');

    const sanitizedSvg = await readBlobText(createdBlob!);
    expect(sanitizedSvg).toContain('<circle');
    expect(sanitizedSvg).not.toMatch(/<script/i);
    expect(sanitizedSvg).not.toMatch(/alert\(/i);
    expect(sanitizedSvg).not.toMatch(/onerror/i);
    expect(sanitizedSvg).not.toMatch(/onload/i);

    unmount();
    expect(revokeSpy).toHaveBeenCalledWith('blob:corpus-svg');
    createSpy.mockRestore();
    revokeSpy.mockRestore();
  });
});
