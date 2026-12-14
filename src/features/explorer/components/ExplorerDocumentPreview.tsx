import { lazy, Suspense, useCallback, useMemo, useState } from 'react';

import { useQuery } from '@tanstack/react-query';
import DOMPurify from 'dompurify';
import { FileQuestion } from 'lucide-react';

import { useApi } from '@/contexts/ApiContext';
import { formatBytes } from '@/utils/formatters';

import { imageMimeType, type ExplorerBinaryPreviewKind, type ExplorerTextPreviewKind } from '../model/previewKind';

const MarkdownViewer = lazy(() =>
  import('@/features/reading/components/viewers/MarkdownViewer').then((module) => ({
    default: module.MarkdownViewer,
  })),
);
const DocxViewer = lazy(() =>
  import('@/features/reading/components/viewers/DocxViewer').then((module) => ({
    default: module.DocxViewer,
  })),
);
const PDFViewer = lazy(() =>
  import('@/features/reading/components/viewers/PDFViewer').then((module) => ({
    default: module.PDFViewer,
  })),
);

/**
 * 32 KiB per `String.fromCharCode` call avoids JS engine argument-stack limits
 * when encoding large binary images into base64 data URLs.
 */
const BASE64_CHUNK_BYTES = 0x8000;

function bytesToBase64(bytes: Uint8Array): string {
  const chunks: string[] = [];
  for (let offset = 0; offset < bytes.length; offset += BASE64_CHUNK_BYTES) {
    chunks.push(String.fromCharCode(...bytes.subarray(offset, offset + BASE64_CHUNK_BYTES)));
  }
  return btoa(chunks.join(''));
}

export type ExplorerDocumentPreviewProps =
  | {
      kind: ExplorerTextPreviewKind;
      fileName: string;
      text: string;
    }
  | {
      kind: ExplorerBinaryPreviewKind;
      root: string;
      relativePath: string;
      filePath: string;
      fileName: string;
      sizeBytes: number;
    };

function SvgPreview({ text, fileName }: { text: string; fileName: string }) {
  const src = useMemo(() => {
    const clean = DOMPurify.sanitize(text, {
      USE_PROFILES: { svg: true, svgFilters: true },
      ADD_TAGS: ['use'],
      FORBID_TAGS: ['script', 'iframe', 'object', 'embed', 'foreignObject'],
      FORBID_ATTR: ['onerror', 'onload', 'onclick', 'onmouseover'],
    });
    if (!clean.trim()) return null;
    return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(clean)}`;
  }, [text]);

  if (!src) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
        <FileQuestion className="h-5 w-5 text-text-muted" strokeWidth={1.5} aria-hidden="true" />
        <p className="text-sm text-text-secondary">Preview unavailable for this image.</p>
      </div>
    );
  }

  return (
    <div className="flex h-full items-center justify-center overflow-auto p-6">
      <img src={src} alt={fileName} className="max-h-full max-w-full rounded-lg object-contain" />
    </div>
  );
}

function RasterImagePreview({
  root,
  relativePath,
  fileName,
  sizeBytes,
}: {
  root: string;
  relativePath: string;
  fileName: string;
  sizeBytes: number;
}) {
  const api = useApi();
  const [renderFailed, setRenderFailed] = useState(false);

  const imageQuery = useQuery({
    queryKey: ['explorer', 'image-preview', root, relativePath] as const,
    queryFn: async () => {
      const result = await api.explorerReadFileBytes(root, relativePath);
      if (!result.ok) throw new Error(result.error || 'Preview unavailable');
      return `data:${imageMimeType(relativePath)};base64,${bytesToBase64(result.data)}`;
    },
    retry: false,
    staleTime: 0,
  });

  if (imageQuery.isPending) {
    return <p className="px-4 py-3 text-xs text-text-muted">Loading preview…</p>;
  }

  if (imageQuery.isError || renderFailed || !imageQuery.data) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
        <FileQuestion className="h-5 w-5 text-text-muted" strokeWidth={1.5} aria-hidden="true" />
        <p className="text-sm text-text-secondary">Preview unavailable for this image.</p>
        <p className="text-xs text-text-muted">{formatBytes(sizeBytes)}</p>
      </div>
    );
  }

  return (
    <div className="flex h-full items-center justify-center overflow-auto p-6">
      <img
        src={imageQuery.data}
        alt={fileName}
        className="max-h-full max-w-full rounded-lg object-contain"
        onError={() => setRenderFailed(true)}
      />
    </div>
  );
}

function ExplorerBinaryDocumentPreview({
  kind,
  root,
  relativePath,
  filePath,
  fileName,
  sizeBytes,
}: {
  kind: ExplorerBinaryPreviewKind;
  root: string;
  relativePath: string;
  filePath: string;
  fileName: string;
  sizeBytes: number;
}) {
  const api = useApi();
  const loadBytes = useCallback(
    () => api.explorerReadFileBytes(root, relativePath),
    [api, root, relativePath],
  );

  if (kind === 'image') {
    return (
      <RasterImagePreview
        root={root}
        relativePath={relativePath}
        fileName={fileName}
        sizeBytes={sizeBytes}
      />
    );
  }

  if (kind === 'pdf') {
    return (
      <div className="h-full min-h-0 overflow-hidden" aria-label={`Preview of ${fileName}`}>
        <Suspense fallback={<p className="px-4 py-3 text-xs text-text-muted">Loading PDF…</p>}>
          <PDFViewer filePath={filePath} title={fileName} loadBytes={loadBytes} />
        </Suspense>
      </div>
    );
  }

  return (
    <div className="h-full min-h-0 overflow-hidden" aria-label={`Preview of ${fileName}`}>
      <Suspense fallback={<p className="px-4 py-3 text-xs text-text-muted">Loading document…</p>}>
        <DocxViewer filePath={filePath} title={fileName} loadBytes={loadBytes} />
      </Suspense>
    </div>
  );
}

/**
 * Rich document and media preview for Explorer files (Markdown, SVG, raster
 * images, PDF, and DOCX). Lazy-loaded from ExplorerFileView so viewer bundles
 * stay out of the initial JS entry chain.
 */
export function ExplorerDocumentPreview(props: ExplorerDocumentPreviewProps) {
  if ('text' in props) {
    if (props.kind === 'markdown') {
      return (
        <div className="h-full overflow-y-auto px-6 py-5" aria-label={`Preview of ${props.fileName}`}>
          <div className="mx-auto max-w-3xl">
            <Suspense fallback={<p className="text-xs text-text-muted">Loading preview…</p>}>
              <MarkdownViewer content={props.text} />
            </Suspense>
          </div>
        </div>
      );
    }
    return <SvgPreview text={props.text} fileName={props.fileName} />;
  }

  return (
    <ExplorerBinaryDocumentPreview
      kind={props.kind}
      root={props.root}
      relativePath={props.relativePath}
      filePath={props.filePath}
      fileName={props.fileName}
      sizeBytes={props.sizeBytes}
    />
  );
}
