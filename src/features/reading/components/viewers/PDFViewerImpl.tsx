import { useCallback, useEffect, useMemo, useRef, useState } from 'react';

import { ChevronLeft, ChevronRight, ZoomIn, ZoomOut , Loader2, AlertCircle } from 'lucide-react';
import { Document, Page, pdfjs } from 'react-pdf';

import { useApi } from '@/contexts/ApiContext';
import {
  hasTauriAssetProtocol,
  isScopedAssetPath,
  readSourceBytes,
} from '@/features/reading/hooks/readSourceFile';
import {
  buildItemTextRenderer,
  findPassagePage,
} from '@/features/reading/model/pdfPassageSearch';
import type { ApiResult } from '@/types';
import type { PassageLocator, PassageMatchTier } from '@/types/conversation';
import type { CorpusSourceRef } from '@/types/corpus';
import { assetUrl } from '@/utils/assetUrl';
import { isRemoteFileSource, resolveLocalPathFromViewerSource } from '@/utils/fileSources';

import 'react-pdf/dist/Page/AnnotationLayer.css';
import 'react-pdf/dist/Page/TextLayer.css';
import '@/features/reading/components/reading.css';

// Configure PDF.js worker (bundled with app for CSP + offline support)
pdfjs.GlobalWorkerOptions.workerSrc = new URL(
  'pdfjs-dist/build/pdf.worker.min.mjs',
  import.meta.url
).toString();

type DestroyablePdfProxy = Parameters<typeof findPassagePage>[0] & {
  destroy?: () => Promise<void> | void;
};

export interface PDFViewerProps {
  filePath: string;
  corpusRef?: CorpusSourceRef;
  title?: string;
  /** Optional custom byte loader (e.g. Explorer root-scoped binary IPC). */
  loadBytes?: () => Promise<ApiResult<Uint8Array>>;
  /**
   * A cited passage to land on. No extractor writes a page number into a
   * chunk, so the page is resolved here by scanning the loaded document — the
   * label is reported back through `onLocationResolved` once it is a fact.
   */
  highlight?: PassageLocator | null;
  onLocationResolved?: (_label: string) => void;
  onMatch?: (_tier: PassageMatchTier) => void;
}

export function PDFViewer({
  filePath,
  corpusRef,
  title: _title,
  loadBytes,
  highlight,
  onLocationResolved,
  onMatch,
}: PDFViewerProps) {
  const api = useApi();
  const [numPages, setNumPages] = useState<number>(0);
  const [pageNumber, setPageNumber] = useState(1);
  const [scale, setScale] = useState(1.0);
  const [isLoading, setIsLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [pdfBytes, setPdfBytes] = useState<Uint8Array | null>(null);
  const [assetSrc, setAssetSrc] = useState<string | null>(null);
  const [isResolvingPassage, setIsResolvingPassage] = useState(false);
  const [passageHit, setPassageHit] = useState<Awaited<ReturnType<typeof findPassagePage>>>(null);
  const pdfProxyRef = useRef<DestroyablePdfProxy | null>(null);
  const loadIdRef = useRef(0);
  const [proxyReadyAt, setProxyReadyAt] = useState(0);
  const containerRef = useRef<HTMLDivElement | null>(null);
  const onLocationResolvedRef = useRef(onLocationResolved);
  onLocationResolvedRef.current = onLocationResolved;
  const onMatchRef = useRef(onMatch);
  onMatchRef.current = onMatch;
  const loadBytesRef = useRef(loadBytes);
  loadBytesRef.current = loadBytes;
  const hasCustomLoader = loadBytes !== undefined;
  const isRemoteSource = useMemo(() => isRemoteFileSource(filePath), [filePath]);
  const highlightText = highlight?.text ?? '';
  const highlightPage = highlight?.page;

  const destroyCurrentProxy = useCallback(() => {
    const proxy = pdfProxyRef.current;
    pdfProxyRef.current = null;
    if (proxy) {
      void Promise.resolve(proxy.destroy?.()).catch(() => {});
    }
  }, []);

  const corpusSourceId = corpusRef?.sourceId;
  const corpusEntryPath = corpusRef?.entryPath;
  const hasCorpusRef = Boolean(corpusSourceId && corpusEntryPath);

  const loadPdfBytes = useCallback(async (resolvedPath: string, loadId: number, preferIpc = false) => {
    try {
      const customLoader = loadBytesRef.current;
      const activeCorpusRef =
        corpusSourceId && corpusEntryPath
          ? { sourceId: corpusSourceId, entryPath: corpusEntryPath }
          : undefined;
      const fileResult = customLoader
        ? await customLoader()
        : activeCorpusRef
          ? await readSourceBytes(resolvedPath, api, activeCorpusRef)
          : preferIpc
            ? await api.readFileBytes(resolvedPath)
            : await readSourceBytes(resolvedPath, api);
      if (!fileResult.ok) {
        throw new Error(fileResult.error || 'Failed to read PDF bytes');
      }
      if (loadIdRef.current === loadId) {
        setPdfBytes(fileResult.data);
      }
    } catch (loadError: unknown) {
      if (loadIdRef.current === loadId) {
        setError(loadError instanceof Error ? loadError.message : 'Failed to load PDF bytes');
        setIsLoading(false);
      }
    }
  }, [api, corpusEntryPath, corpusSourceId]);

  useEffect(() => {
    loadIdRef.current += 1;
    const loadId = loadIdRef.current;

    setIsLoading(true);
    setError(null);
    setNumPages(0);
    setPageNumber(1);
    setPdfBytes(null);
    setAssetSrc(null);
    destroyCurrentProxy();
    setPassageHit(null);

    if (hasCustomLoader || hasCorpusRef) {
      void loadPdfBytes(filePath, loadId, !hasCustomLoader);
      return () => {
        loadIdRef.current += 1;
        destroyCurrentProxy();
      };
    }

    if (isRemoteSource) {
      return () => {
        loadIdRef.current += 1;
        destroyCurrentProxy();
      };
    }

    const resolvedPath = resolveLocalPathFromViewerSource(filePath);
    if (hasTauriAssetProtocol() && isScopedAssetPath(resolvedPath)) {
      setAssetSrc(assetUrl(resolvedPath));
    } else {
      void loadPdfBytes(resolvedPath, loadId);
    }

    return () => {
      loadIdRef.current += 1;
      destroyCurrentProxy();
    };
  }, [destroyCurrentProxy, filePath, hasCorpusRef, hasCustomLoader, isRemoteSource, loadPdfBytes]);

  const onDocumentLoadSuccess = useCallback((proxy: { numPages: number }) => {
    const nextProxy = proxy as DestroyablePdfProxy;
    if (pdfProxyRef.current && pdfProxyRef.current !== nextProxy) {
      void Promise.resolve(pdfProxyRef.current.destroy?.()).catch(() => {});
    }
    // Keep the proxy: passage resolution needs `getPage`/`getTextContent`,
    // which only this object exposes.
    pdfProxyRef.current = nextProxy;
    setProxyReadyAt(Date.now());
    setNumPages(proxy.numPages);
    setIsLoading(false);
    setPageNumber((current) => (current > proxy.numPages ? 1 : current));
  }, []);

  useEffect(() => {
    setPassageHit(null);
    setIsResolvingPassage(false);
    const proxy = pdfProxyRef.current;
    if (!proxy || !highlightText.trim()) return;

    const signal = { aborted: false };
    setIsResolvingPassage(true);
    void findPassagePage(proxy, highlightText, { signal, preferredPage: highlightPage })
      .then((hit) => {
        if (signal.aborted) return;
        if (hit) {
          setPageNumber(hit.page);
          setPassageHit(hit);
          onLocationResolvedRef.current?.(`p. ${hit.page}`);
          onMatchRef.current?.('exact');
          return;
        }
        onMatchRef.current?.('none');
      })
      .catch(() => {
        if (!signal.aborted) onMatchRef.current?.('none');
      })
      .finally(() => {
        if (!signal.aborted) setIsResolvingPassage(false);
      });

    return () => {
      signal.aborted = true;
    };
  }, [proxyReadyAt, highlightText, highlightPage]);

  const customTextRenderer = useMemo(
    () =>
      passageHit?.needle && pageNumber === passageHit.page
        ? buildItemTextRenderer(passageHit.marks)
        : undefined,
    [passageHit, pageNumber]
  );

  const scrollToMark = useCallback(() => {
    containerRef.current
      ?.querySelector('.lattice-pdf-mark')
      ?.scrollIntoView?.({ block: 'center' });
  }, []);

  const onDocumentLoadError = useCallback((loadError: Error) => {
    if (assetSrc) {
      setAssetSrc(null);
      setIsLoading(true);
      void loadPdfBytes(resolveLocalPathFromViewerSource(filePath), loadIdRef.current, true);
      return;
    }
    console.error('PDF load error:', loadError);
    setError(loadError.message);
    setIsLoading(false);
  }, [assetSrc, filePath, loadPdfBytes]);

  const goToPrevPage = () => setPageNumber((p) => Math.max(1, p - 1));
  const goToNextPage = () => setPageNumber((p) => Math.min(numPages, p + 1));
  const zoomIn = () => setScale((s) => Math.min(3.0, s + 0.2));
  const zoomOut = () => setScale((s) => Math.max(0.5, s - 0.2));
  const pdfSource = useMemo(
    () =>
      !hasCustomLoader && !hasCorpusRef && isRemoteSource
        ? filePath
        : (assetSrc ?? (pdfBytes ? { data: pdfBytes } : null)),
    [assetSrc, filePath, hasCorpusRef, hasCustomLoader, isRemoteSource, pdfBytes]
  );

  if (error) {
    return (
      <div className="flex items-center justify-center h-full p-8 bg-[hsl(var(--surface))]">
        <div className="text-center space-y-2">
          <AlertCircle className="w-12 h-12 text-[hsl(var(--danger-fg))] mx-auto" />
          <p className="text-[hsl(var(--danger-fg))] font-medium">Failed to load PDF</p>
          <p className="text-sm text-[hsl(var(--text-secondary))]">{error}</p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full flex-col bg-surface">
      {/* Toolbar */}
      <div className="flex items-center justify-between border-b border-border-subtle bg-bg px-4 py-2">
        {/* Page navigation */}
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={goToPrevPage}
            disabled={pageNumber <= 1}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40"
            aria-label="Previous page"
          >
            <ChevronLeft className="h-4 w-4" />
          </button>
          <span className="min-w-[100px] text-center text-xs font-medium tabular-nums text-text-primary">
            {isResolvingPassage
              ? 'Finding the passage…'
              : `Page ${pageNumber} of ${numPages || '...'}`}
          </span>
          <button
            type="button"
            onClick={goToNextPage}
            disabled={pageNumber >= numPages}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40"
            aria-label="Next page"
          >
            <ChevronRight className="h-4 w-4" />
          </button>
        </div>

        {/* Zoom controls */}
        <div className="flex items-center gap-1.5">
          <button
            type="button"
            onClick={zoomOut}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            aria-label="Zoom out"
          >
            <ZoomOut className="h-4 w-4" />
          </button>
          <span className="min-w-[48px] text-center text-xs font-medium tabular-nums text-text-primary">
            {Math.round(scale * 100)}%
          </span>
          <button
            type="button"
            onClick={zoomIn}
            className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            aria-label="Zoom in"
          >
            <ZoomIn className="h-4 w-4" />
          </button>
        </div>
      </div>

      {/* PDF content area */}
      <div
        ref={containerRef}
        className="flex-1 overflow-auto flex items-start justify-center p-8 relative"
      >
        {isLoading && (
          <div className="absolute inset-0 flex items-center justify-center bg-[hsl(var(--surface))]/70">
            <Loader2 className="w-8 h-8 animate-spin text-[hsl(var(--accent))]" />
          </div>
        )}
        {pdfSource ? (
          <div className="shadow-md rounded-lg overflow-hidden">
            <Document
              file={pdfSource}
              onLoadSuccess={onDocumentLoadSuccess}
              onLoadError={onDocumentLoadError}
              loading={
                <div className="flex items-center justify-center p-12 bg-[hsl(var(--bg))]">
                  <Loader2 className="w-8 h-8 animate-spin text-[hsl(var(--accent))]" />
                </div>
              }
            >
              <Page
                pageNumber={pageNumber}
                scale={scale}
                renderTextLayer
                renderAnnotationLayer
                customTextRenderer={customTextRenderer}
                onRenderTextLayerSuccess={customTextRenderer ? scrollToMark : undefined}
              />
            </Document>
          </div>
        ) : (
          <div className="flex items-center justify-center p-12 bg-[hsl(var(--bg))] rounded-lg shadow-md">
            <Loader2 className="w-8 h-8 animate-spin text-[hsl(var(--accent))]" />
          </div>
        )}
      </div>
    </div>
  );
}
