import { useQuery } from '@tanstack/react-query';
import DOMPurify from 'dompurify';
import { AlertCircle, Loader2 } from 'lucide-react';

import { useApi } from '@/contexts/ApiContext';
import { readingKeys, readSourceBytes } from '@/features/reading/hooks/readSourceFile';
import { useEffectiveTheme } from '@/hooks/useApplyTheme';
import type { ApiClient } from '@/lib/api';
import type { ApiResult } from '@/types';
import type { CorpusSourceRef } from '@/types/corpus';

interface DocxViewerProps {
  filePath: string;
  corpusRef?: CorpusSourceRef;
  title?: string;
  /** Optional custom byte loader (e.g. Explorer root-scoped binary IPC). */
  loadBytes?: () => Promise<ApiResult<Uint8Array>>;
}

/** The document as sanitized HTML, ready for a sandboxed frame. */
async function loadDocxHtml(
  filePath: string,
  api: ApiClient,
  corpusRef?: CorpusSourceRef,
  loadBytes?: () => Promise<ApiResult<Uint8Array>>,
): Promise<string> {
  const fileResult = loadBytes ? await loadBytes() : await readSourceBytes(filePath, api, corpusRef);
  if (!fileResult.ok) {
    throw new Error(fileResult.error || 'Failed to read DOCX bytes');
  }

  const bytes = fileResult.data;
  const arrayBuffer = bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength);
  const mammoth = await import('mammoth');
  const result = await mammoth.convertToHtml({ arrayBuffer });
  const sanitized = DOMPurify.sanitize(result.value, {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ['style', 'link', 'meta', 'form', 'base'],
    FORBID_ATTR: ['style', 'color', 'bgcolor', 'background', 'href', 'xlink:href', 'formaction'],
  });

  const wrapped = `<!DOCTYPE html>
<html>
<head>
<meta charset="UTF-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none';">
<meta name="viewport" content="width=device-width, initial-scale=1.0">
<style>
body { font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif; max-width: 860px; margin: 32px auto; padding: 0 20px; line-height: 1.6; color: CanvasText; background: Canvas; }
img { max-width: 100%; height: auto; }
table { border-collapse: collapse; width: 100%; }
table, th, td { border: 1px solid color-mix(in srgb, CanvasText 20%, Canvas); }
th, td { padding: 8px; text-align: left; }
blockquote { border-left: 4px solid color-mix(in srgb, CanvasText 20%, Canvas); margin: 0; padding-left: 16px; color: color-mix(in srgb, CanvasText 75%, Canvas); }
code, pre { background: color-mix(in srgb, CanvasText 6%, Canvas); }
pre { padding: 12px; overflow-x: auto; }
</style>
</head>
<body>
${sanitized}
</body>
</html>`;
  return wrapped;
}

export function DocxViewer({ filePath, corpusRef, title, loadBytes }: DocxViewerProps) {
  const api = useApi();
  const theme = useEffectiveTheme();
  const docxQuery = useQuery({
    queryKey: corpusRef
      ? readingKeys.corpusDocxHtml(corpusRef.sourceId, corpusRef.entryPath)
      : readingKeys.docxHtml(filePath),
    queryFn: () => loadDocxHtml(filePath, api, corpusRef, loadBytes),
    retry: false,
    staleTime: 0,
  });
  const htmlContent = docxQuery.data ?? '';
  const isLoading = docxQuery.isPending;
  const error = docxQuery.isError
    ? docxQuery.error instanceof Error ? docxQuery.error.message : 'Failed to load DOCX'
    : null;

  if (isLoading) {
    return (
      <div className="flex h-full items-center justify-center">
        <Loader2 className="h-8 w-8 animate-spin text-text-muted" />
      </div>
    );
  }

  if (error) {
    return (
      <div className="flex h-full items-center justify-center p-8">
        <div className="space-y-2 text-center">
          <AlertCircle className="mx-auto h-10 w-10 text-danger-fg" />
          <p className="font-medium text-danger-fg">Failed to load DOCX</p>
          <p className="text-sm text-text-secondary">{error}</p>
        </div>
      </div>
    );
  }

  return (
    <div className="h-full flex flex-col bg-[hsl(var(--bg))]">
      {title && (
        <div className="px-6 py-4 border-b">
          <h1 className="text-xl font-semibold text-[hsl(var(--text-primary))]">{title}</h1>
        </div>
      )}
      <iframe
        srcDoc={htmlContent.replace('<style>', `<style>:root { color-scheme: ${theme}; }`)}
        className="flex-1 w-full border-0"
        sandbox=""
        referrerPolicy="no-referrer"
        title={title || 'DOCX Document'}
      />
    </div>
  );
}
