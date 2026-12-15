import { render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { PDFViewer } from '../PDFViewer';

const { items, proxy, readFileBytes, corpusReadEntryBytes, seenFiles } = vi.hoisted(() => {
  const items = ['Unrelated heading', 'This cited passage', 'continues on another line', 'and must be highlighted.', 'Unrelated footer'];
  return {
    items,
    proxy: {
      numPages: 2,
      getPage: vi.fn(async () => ({
        getTextContent: async () => ({ items: items.map(str => ({ str })) }),
      })),
    },
    readFileBytes: vi.fn(async () => ({ ok: true as const, data: new Uint8Array([1]) })),
    corpusReadEntryBytes: vi.fn(async () => ({ ok: true as const, data: new Uint8Array([2, 3]) })),
    seenFiles: [] as unknown[],
  };
});
vi.mock('@/lib/api', () => ({
  default: {
    readFileBytes,
    corpusReadEntryBytes,
  },
}));
vi.mock('react-pdf', async () => {
  const { useEffect } = await import('react');
  return {
    pdfjs: { GlobalWorkerOptions: {} },
    Document: ({ file, onLoadSuccess, children }: { file?: unknown; onLoadSuccess: (_proxy: typeof proxy) => void; children: React.ReactNode }) => {
      seenFiles.push(file);
      useEffect(() => { onLoadSuccess(proxy); }, [onLoadSuccess]);
      return children;
    },
    Page: ({ customTextRenderer, pageNumber }: { customTextRenderer?: (_item: { str: string; itemIndex: number }) => string; pageNumber: number }) => (
      <div data-testid="pdf-text" data-page={pageNumber}>
        {items.map((str, itemIndex) => <span key={itemIndex} dangerouslySetInnerHTML={{ __html: customTextRenderer?.({ str, itemIndex }) ?? str }} />)}
      </div>
    ),
  };
});

describe('PDF citation navigation', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    seenFiles.length = 0;
  });

  it('highlights across lines even with a known page, then clears marks for an unmatched citation', async () => {
    const onMatch = vi.fn();
    const { rerender } = render(<PDFViewer filePath="/test.pdf" highlight={{ text: items.slice(1, 4).join(' '), page: 2 }} onMatch={onMatch} />);
    await waitFor(() => expect(screen.getByTestId('pdf-text').querySelectorAll('mark')).toHaveLength(3), { timeout: 5000 });
    expect(screen.getByTestId('pdf-text')).toHaveAttribute('data-page', '2');
    expect(onMatch).toHaveBeenLastCalledWith('exact');
    rerender(<PDFViewer filePath="/test.pdf" highlight={{ text: 'A completely different passage absent from this PDF', page: 1 }} onMatch={onMatch} />);
    await waitFor(() => expect(onMatch).toHaveBeenLastCalledWith('none'));
    expect(screen.getByTestId('pdf-text').querySelectorAll('mark')).toHaveLength(0);
  });

  it('prefers custom loadBytes over corpusRef and falls back to corpusRef when loadBytes is absent', async () => {
    const customBytes = new Uint8Array([9, 8, 7]);
    const loadBytes = vi.fn(async () => ({ ok: true as const, data: customBytes }));
    const corpusRef = { sourceId: 'explorer:abc', entryPath: 'papers/paper.pdf' };

    const first = render(
      <PDFViewer filePath="/repo/papers/paper.pdf" corpusRef={corpusRef} loadBytes={loadBytes} />,
    );
    await waitFor(() => expect(loadBytes).toHaveBeenCalledTimes(1));
    await waitFor(() => {
      expect(seenFiles).toContainEqual({ data: customBytes });
    });
    expect(corpusReadEntryBytes).not.toHaveBeenCalled();
    expect(readFileBytes).not.toHaveBeenCalled();
    first.unmount();

    seenFiles.length = 0;
    const corpusBytes = new Uint8Array([4, 5, 6]);
    corpusReadEntryBytes.mockResolvedValueOnce({ ok: true as const, data: corpusBytes });

    render(<PDFViewer filePath="/repo/papers/paper.pdf" corpusRef={corpusRef} />);
    await waitFor(() => {
      expect(corpusReadEntryBytes).toHaveBeenCalledWith('explorer:abc', 'papers/paper.pdf');
    });
    await waitFor(() => {
      expect(seenFiles).toContainEqual({ data: corpusBytes });
    });
    expect(readFileBytes).not.toHaveBeenCalled();
  });
});
