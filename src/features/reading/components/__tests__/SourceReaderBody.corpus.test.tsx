import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { Dialog } from '@/components/ui/dialog';
import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { SourceReaderBody } from '@/features/reading/components/SourceReaderBody';
import { ImageViewer } from '@/features/reading/components/viewers/ImageViewer';
import type { SourceWithMetadata } from '@/types/conversation';

const mocks = vi.hoisted(() => ({
  navigate: vi.fn(),
  corpusReadEntry: vi.fn(),
  corpusReadEntryBytes: vi.fn(),
  corpusRevealEntry: vi.fn(),
  readFileContent: vi.fn(),
  savedWebArticle: vi.fn(),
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
vi.mock('@/features/reading', () => ({
  PassageHighlighter: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  SelectionToolbar: () => null,
  useTextSelection: () => null,
}));
vi.mock('@/features/reading/snapshot/api', () => ({
  getWebPageSnapshot: vi.fn().mockResolvedValue(null),
  captureWebPageSnapshot: vi.fn(),
  listWebPageSnapshots: vi.fn(),
}));
vi.mock('@/features/reading/components/CitationRail', () => ({ CitationRail: () => null }));
vi.mock('@/features/reading/components/JournalCapturePreview', () => ({ JournalCapturePreview: () => null }));
vi.mock('@/features/reading/components/viewers/TextViewer', () => ({
  TextViewer: ({ content }: { content: string }) => <div data-testid="corpus-text">{content}</div>,
}));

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

function renderReader(source: SourceWithMetadata) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onClose = vi.fn();
  render(
    <ApiProvider client={makeApi()}>
      <QueryClientProvider client={client}>
        <Dialog open>
          <SourceReaderBody presentation="dialog" source={source} onClose={onClose} />
        </Dialog>
      </QueryClientProvider>
    </ApiProvider>,
  );
  return { onClose };
}

describe('SourceReaderBody with corpusRef', () => {
  beforeEach(() => {
    vi.clearAllMocks();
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

  it('surfaces tooLarge and binary responses cleanly with Open in Explorer action', async () => {
    mocks.corpusReadEntry.mockResolvedValueOnce({
      ok: true,
      data: {
        sourceId: 'explorer:abc',
        path: 'assets/dump.txt',
        name: 'dump.txt',
        mimeType: 'text/plain',
        language: null,
        sizeBytes: 25_000_000,
        modifiedAt: null,
        text: null,
        lineCount: null,
        binary: false,
        tooLarge: true,
        rootPath: '/Users/ada/repo',
      },
    });

    renderReader(makeCorpusSource({ fileName: 'dump.txt', fileSizeBytes: 25_000_000 }));
    await waitFor(() => {
      expect(screen.getByText('File too large to preview')).toBeInTheDocument();
    });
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

  it('loads corpus SVG bytes via corpusReadEntryBytes, sanitizes scripts, and revokes object URL on unmount', async () => {
    const svg = '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script><circle r="5"/></svg>';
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

    unmount();
    expect(revokeSpy).toHaveBeenCalledWith('blob:corpus-svg');
    createSpy.mockRestore();
    revokeSpy.mockRestore();
  });
});
