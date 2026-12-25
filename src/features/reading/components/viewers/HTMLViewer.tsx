import { useMemo, useState } from 'react';

import { useQuery } from '@tanstack/react-query';
import { Loader2, AlertCircle, ExternalLink, Link2 } from 'lucide-react';

import { useApi } from '@/contexts/ApiContext';
import { readCorpusEntryText, readingKeys, readSourceText } from '@/features/reading/hooks/readSourceFile';
import { useEffectiveTheme } from '@/hooks/useApplyTheme';
import type { ApiClient } from '@/lib/api';
import type { SavedWebArticleDto } from '@/lib/bindings';
import type { CorpusSourceRef } from '@/types/corpus';
import { openExternalUrl } from '@/utils/openExternalUrl';
import { handleAsyncEvent } from '@/utils/promiseHandlers';

import { htmlReadingDocument } from './htmlReadingDocument';

type HTMLViewerProps =
  | { htmlPath: string; corpusRef?: CorpusSourceRef; title?: string; showTitle?: boolean }
  | { article: SavedWebArticleDto; showTitle?: boolean };

const EMPTY_LINKS: string[] = [];

interface LoadedPage {
  html: string;
  fallbackNotice: string | null;
}

const escapeHtml = (text: string) =>
  text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');

/** An HTML file, read as it is. */
async function loadHtmlFile(
  htmlPath: string,
  api: ApiClient,
  corpusRef?: CorpusSourceRef,
): Promise<LoadedPage> {
  if (corpusRef) {
    const result = await readCorpusEntryText(corpusRef, api);
    if (!result.ok) throw new Error(result.error || 'Failed to load HTML');
    if (result.data.tooLarge) throw new Error('HTML file is too large to preview');
    if (result.data.binary || result.data.text === null) throw new Error('HTML file could not be read as text');
    return { html: result.data.text, fallbackNotice: null };
  }
  const result = await readSourceText(htmlPath, api);
  if (!result.ok) throw new Error(result.error || 'Failed to load HTML');
  return { html: result.data, fallbackNotice: null };
}

/** The saved page of an article, or its text when the page is gone or cannot be read. */
async function loadSavedArticle(article: SavedWebArticleDto, api: ApiClient): Promise<LoadedPage> {
  if (article.pagePath !== null) {
    const page = await readSourceText(article.pagePath, api);
    if (page.ok) return { html: page.data, fallbackNotice: null };
  }
  const text = await readSourceText(article.textPath, api);
  if (!text.ok) throw new Error(text.error || 'Failed to load HTML');
  return {
    html: `<pre>${escapeHtml(text.data)}</pre>`,
    fallbackNotice: 'Archived HTML missing. Showing markdown snapshot.',
  };
}

/**
 * HTMLViewer - Renders web article HTML in a null-origin sandboxed iframe
 *
 * Security: Uses sandbox="" with a frame-level CSP meta tag to prevent script
 * execution and isolate the preview from the Tauri webview origin while
 * allowing sanitized inline styles and data-URI images to render.
 */
export function HTMLViewer(props: HTMLViewerProps) {
  const api = useApi();
  if ('article' in props) {
    const { article } = props;
    return (
      <ReadingPage
        readPath={article.pagePath ?? article.textPath}
        load={() => loadSavedArticle(article, api)}
        title={article.title}
        showTitle={props.showTitle}
        originalUrl={article.url}
        links={article.links}
      />
    );
  }
  const { htmlPath, corpusRef } = props;
  const readKey = corpusRef
    ? `${corpusRef.sourceId}:${corpusRef.entryPath}`
    : htmlPath;
  return (
    <ReadingPage
      readPath={readKey}
      load={() => loadHtmlFile(htmlPath, api, corpusRef)}
      title={props.title ?? null}
      showTitle={props.showTitle}
      originalUrl={null}
      links={EMPTY_LINKS}
    />
  );
}

interface ReadingPageProps {
  /** The file the page is read from; the query is keyed by it. */
  readPath: string;
  load: () => Promise<LoadedPage>;
  title: string | null;
  showTitle?: boolean;
  originalUrl: string | null;
  links: string[];
}

function ReadingPage({ readPath, load, title, showTitle = false, originalUrl, links }: ReadingPageProps) {
  const theme = useEffectiveTheme();
  const pageQuery = useQuery({
    queryKey: readingKeys.archivedPage(readPath),
    queryFn: load,
    retry: false,
    staleTime: 0,
  });
  const page = pageQuery.data;
  const htmlContent = page?.html ?? '';
  const fallbackNotice = page?.fallbackNotice ?? null;
  const isLoading = pageQuery.isPending;
  const error = pageQuery.isError
    ? pageQuery.error instanceof Error ? pageQuery.error.message : 'Unknown error'
    : null;
  // The link list starts folded for every page.
  const [linksShownFor, setLinksShownFor] = useState<string | null>(null);
  const showLinks = linksShownFor === readPath;
  const readingDocument = useMemo(() => htmlReadingDocument(htmlContent, theme), [htmlContent, theme]);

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
          <p className="font-medium text-danger-fg">Failed to load article</p>
          <p className="text-sm text-text-secondary">{error}</p>
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col bg-bg">
      {showTitle && title && (
        <div className="border-b border-border-subtle px-6 py-4">
          <h1 className="m-0 font-sans text-xl font-semibold text-text-primary">{title}</h1>
        </div>
      )}
      {(originalUrl || links.length > 0) && (
        <div className="border-b border-border-subtle bg-surface/40 px-4 py-2.5">
          <div className="flex flex-wrap items-center gap-2">
            {originalUrl && (
              <button
                type="button"
                onClick={handleAsyncEvent(() => openExternalUrl(originalUrl))}
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary transition-colors duration-fast hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              >
                <ExternalLink size={13} />
                Open Original URL
              </button>
            )}
            {links.length > 0 && (
              <button
                type="button"
                className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-border-subtle bg-surface px-3 text-xs font-medium text-text-secondary transition-colors duration-fast hover:border-border-default hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                onClick={() => setLinksShownFor(showLinks ? null : readPath)}
              >
                <Link2 size={12} />
                {showLinks ? 'Hide' : 'Show'} links ({links.length})
              </button>
            )}
          </div>
          {showLinks && links.length > 0 && (
            <div className="mt-2.5 flex max-h-36 flex-col gap-1.5 overflow-auto rounded-xl border border-border-subtle bg-surface p-3">
              {links.map((link, index) => (
                <button
                  key={`${link}-${index}`}
                  type="button"
                  className="break-all text-left text-xs text-accent hover:underline"
                  onClick={handleAsyncEvent(() => openExternalUrl(link))}
                >
                  {link}
                </button>
              ))}
            </div>
          )}
        </div>
      )}
      {fallbackNotice && (
        <div className="px-6 py-2 border-b bg-[hsl(var(--warning-muted))] text-[hsl(var(--warning-fg))] text-xs">
          {fallbackNotice}
        </div>
      )}
      <div className="flex-1 min-h-0 rounded-xl border border-border-subtle bg-surface shadow-sheet">
        <iframe
          srcDoc={readingDocument}
          className="h-full w-full border-0"
          sandbox=""
          referrerPolicy="no-referrer"
          title={title || 'Web Article'}
        />
      </div>
    </div>
  );
}
