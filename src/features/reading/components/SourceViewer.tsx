import { lazy, Suspense, type ReactNode } from 'react';

import { AudioViewer, audioViewerPropsFromSource } from '@/features/reading/components/viewers/AudioViewer';
import { DocxViewer } from '@/features/reading/components/viewers/DocxViewer';
import { HTMLViewer } from '@/features/reading/components/viewers/HTMLViewer';
import { ImageViewer } from '@/features/reading/components/viewers/ImageViewer';
import { MarkdownViewer } from '@/features/reading/components/viewers/MarkdownViewer';
import { PDFViewer } from '@/features/reading/components/viewers/PDFViewer';
import type { SavedWebArticleDto } from '@/lib/bindings';
import type {
  PassageLocator,
  PassageMatchTier,
  SourceWithMetadata,
} from '@/types/conversation';
import { formatFileSize, getLanguageFromFileName } from '@/utils/files';

const TextViewer = lazy(() =>
  import('@/features/reading/components/viewers/TextViewer').then((module) => ({
    default: module.TextViewer,
  })),
);

const TEXT_VIEWER_FALLBACK = (
  <div className="flex h-full items-center justify-center text-sm text-text-muted">
    Loading viewer…
  </div>
);

interface SourceViewerProps {
  source: SourceWithMetadata;
  mimeType: string;
  isFileTooLarge: boolean;
  isBinary?: boolean;
  isFileLarge: boolean;
  maxPreviewSize: number;
  /** The file's text, or the path it is read from, is still on its way. */
  isLoading: boolean;
  content: string;
  error: string | null;
  /** What the citation saved of the passage, shown when the file cannot be read. */
  savedCitationText: string;
  previewFilePath: string;
  initialLocator: PassageLocator | null;
  onLocationResolved: (_label: string) => void;
  onMatch: (_tier: PassageMatchTier) => void;
  /** The web archive's record of the file, when it is a saved article. */
  savedArticle: SavedWebArticleDto | null;
  /** The web citation's view, when the source shows as a web article. */
  webArticle: ReactNode;
  onOpenPrimary: () => void;
  onOpenInExplorer?: () => void;
}

/** The viewer for the source: picked by size, load state, and kind of file. */
export const SourceViewer = ({
  source,
  mimeType,
  isFileTooLarge,
  isBinary = false,
  isFileLarge,
  maxPreviewSize,
  isLoading,
  content,
  error,
  savedCitationText,
  previewFilePath,
  initialLocator,
  onLocationResolved,
  onMatch,
  savedArticle,
  webArticle,
  onOpenPrimary,
  onOpenInExplorer,
}: SourceViewerProps) => {
  const corpusRef = source.corpusRef;

  // File too large - show error message
  if (isFileTooLarge) {
    return (
      <div className="flex flex-col items-center justify-center h-64 text-center px-6">
        <div className="text-[hsl(var(--warning-fg))] mb-4">
          <svg className="w-16 h-16 mx-auto" fill="none" stroke="currentColor" viewBox="0 0 24 24">
            <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z" />
          </svg>
        </div>
        <p className="text-lg font-semibold text-[hsl(var(--text-primary))] mb-2">
          File too large to preview
        </p>
        <p className="text-sm text-[hsl(var(--text-secondary))] mb-4">
          {source.fileSizeBytes > 0
            ? `This file is ${formatFileSize(source.fileSizeBytes)}. Preview limit is ${formatFileSize(maxPreviewSize)}.`
            : 'This file exceeds the inline text preview limit.'}
        </p>
        {onOpenInExplorer ? (
          <button
            type="button"
            onClick={onOpenInExplorer}
            className="inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-ui font-medium text-action-fg shadow-action transition-colors duration-fast hover:bg-action-hover focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            Open in Explorer
          </button>
        ) : !corpusRef ? (
          <button
            type="button"
            onClick={onOpenPrimary}
            className="inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-ui font-medium text-action-fg shadow-action transition-colors duration-fast hover:bg-action-hover focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            Open externally
          </button>
        ) : null}
      </div>
    );
  }

  if (isLoading) {
    return (
      <div className="flex flex-col items-center justify-center h-64">
        <div className="animate-spin rounded-full h-12 w-12 border-b-2 border-[hsl(var(--accent))] mb-4" />
        {isFileLarge && (
          <p className="text-sm text-[hsl(var(--text-tertiary))]">
            Loading large file ({formatFileSize(source.fileSizeBytes)})...
          </p>
        )}
      </div>
    );
  }

  if (webArticle) {
    return webArticle;
  }

  if (error) {
    if (savedCitationText) {
      return (
        <div className="flex min-h-full flex-col">
          <p role="status" className="mb-4 rounded-md border border-border-subtle bg-surface-raised px-4 py-3 text-sm text-[hsl(var(--text-secondary))]">
            The original file is unavailable. Showing saved citation text; this is not a full file snapshot.
          </p>
          <Suspense fallback={TEXT_VIEWER_FALLBACK}>
            <TextViewer content={savedCitationText} language="text" />
          </Suspense>
        </div>
      );
    }
    return (
      <div className="flex flex-col items-center justify-center h-64 text-center">
        <p className="text-[hsl(var(--danger-fg))] mb-2">Couldn't load file</p>
        <p className="text-sm text-[hsl(var(--text-muted))]">{error}</p>
      </div>
    );
  }

  // Web archive articles should render from captured HTML snapshot, not raw markdown text.
  if (savedArticle) {
    return <HTMLViewer article={savedArticle} />;
  }

  // Route to appropriate viewer based on MIME type
  if (mimeType === 'application/pdf') {
    return (
      <PDFViewer
        filePath={previewFilePath}
        corpusRef={corpusRef}
        highlight={initialLocator}
        onLocationResolved={onLocationResolved}
        onMatch={onMatch}
      />
    );
  }

  if (mimeType === 'text/html') {
    return <HTMLViewer htmlPath={previewFilePath} corpusRef={corpusRef} title={source.fileName} />;
  }

  if (
    mimeType === 'application/vnd.openxmlformats-officedocument.wordprocessingml.document' ||
    previewFilePath.toLowerCase().endsWith('.docx')
  ) {
    return <DocxViewer filePath={previewFilePath} corpusRef={corpusRef} />;
  }

  if (mimeType.startsWith('audio/')) {
    return (
      <AudioViewer
        filePath={previewFilePath}
        corpusRef={corpusRef}
        mimeType={mimeType}
        {...audioViewerPropsFromSource(source)}
      />
    );
  }

  if (mimeType.startsWith('image/')) {
    return <ImageViewer filePath={previewFilePath} corpusRef={corpusRef} mimeType={mimeType} />;
  }

  if (isBinary) {
    return (
      <div className="flex h-64 flex-col items-center justify-center px-6 text-center">
        <p className="mb-2 text-base font-semibold text-[hsl(var(--text-primary))]">
          Binary file cannot be previewed as text
        </p>
        <p className="mb-4 text-sm text-[hsl(var(--text-secondary))]">
          {source.fileSizeBytes > 0 ? formatFileSize(source.fileSizeBytes) : source.fileName}
        </p>
        {onOpenInExplorer ? (
          <button
            type="button"
            onClick={onOpenInExplorer}
            className="inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-ui font-medium text-action-fg shadow-action transition-colors duration-fast hover:bg-action-hover focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            Open in Explorer
          </button>
        ) : null}
      </div>
    );
  }

  if (
    mimeType.startsWith('text/x-') ||
    mimeType === 'application/javascript' ||
    mimeType === 'text/javascript' ||
    mimeType === 'text/javascript-jsx' ||
    mimeType === 'text/typescript' ||
    mimeType === 'text/typescript-jsx' ||
    mimeType === 'text/css' ||
    mimeType === 'application/json' ||
    mimeType === 'application/xml' ||
    mimeType === 'text/xml'
  ) {
    const language = getLanguageFromFileName(source.fileName);
    return (
      <Suspense fallback={TEXT_VIEWER_FALLBACK}>
        <TextViewer content={content} language={language} />
      </Suspense>
    );
  }

  if (mimeType === 'text/markdown' || source.fileName.endsWith('.md')) {
    return <MarkdownViewer content={content} />;
  }

  // Fallback: plain text
  return (
    <Suspense fallback={TEXT_VIEWER_FALLBACK}>
      <TextViewer content={content} language="text" />
    </Suspense>
  );
};
