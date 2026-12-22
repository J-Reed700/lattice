/**
 * Single canonical source-of-truth adapter: turns every source or document
 * representation across Lattice into a `SourceWithMetadata` + optional
 * `PassageLocator` for `SourceReaderBody` / `FilePreviewModal` / `ReaderPane`.
 *
 * No surface constructs ad-hoc reader payloads or kicks users out to external
 * browsers or legacy viewers: every surface speaks through these constructors.
 */

import type {
  ConversationLinkedDocumentDto,
  LearningEvidencePassageDto,
  LearningSourceLibraryItemDto,
  LearningSourceVersionDto,
  LearningSourceVersionSummaryDto,
  RecentDocument,
  StudySourceDto,
  SupportDto,
} from '@/lib/bindings';
import { displayHostname } from '@/shared/sources/libraryPaths';
import { formatSourceLocation } from '@/shared/sources/passageLocator';
import type { DocumentMetadata, SearchResult } from '@/types';
import type { PassageLocator, SourceWithMetadata } from '@/types/conversation';
import type { CorpusEntryDto, CorpusSearchHitDto, CorpusSourceDto } from '@/types/corpus';
import { mimeTypeForPath } from '@/utils/mimeTypes';
import { getSourceExternalUrl, isCourseSource, isHttpUrl, isWebSource } from '@/utils/sourcePreview';

export interface ResolvedReaderTarget {
  source: SourceWithMetadata;
  locator: PassageLocator | null;
}

/** The ID when it names a vault document, else `null`: the prefixes mark IDs made up for the reader. */
function realDocumentId(id: string | null | undefined): string | null {
  const trimmed = id?.trim();
  if (!trimmed || /^(?:web|course|source):/.test(trimmed)) return null;
  return trimmed;
}

/**
 * Returns the real vault document ID for a source, or `null` if the source has
 * only a synthetic identifier (`web:...`, `course:...`, raw file path, or
 * learning passage ID).
 */
export function resolveVaultDocumentId(source: SourceWithMetadata): string | null {
  if (source.vaultDocumentId !== undefined) {
    const trimmed = source.vaultDocumentId?.trim();
    return trimmed || null;
  }
  if (isWebSource(source) || isCourseSource(source)) return null;
  return realDocumentId(source.documentId);
}

function resolveMimeType(fileType?: string | null, filePath?: string | null, category?: string | null): string {
  const raw = (fileType ?? '').trim().toLowerCase();
  if (raw.includes('/')) return raw;
  if (raw === 'web' || raw === 'web_article') return 'text/html';
  if (raw === 'text') return 'text/plain';
  const fromFileType = raw ? mimeTypeForPath(`file.${raw}`) : '';
  if (fromFileType) return fromFileType;
  const fromPath = filePath ? mimeTypeForPath(filePath) : '';
  if (fromPath) return fromPath;
  const cat = (category ?? '').trim().toLowerCase();
  if (cat.includes('web') || (filePath && isHttpUrl(filePath))) return 'text/html';
  return 'text/plain';
}

function fileNameFromPathOrUrl(pathOrUrl: string, fallback = 'Untitled source'): string {
  const trimmed = pathOrUrl.trim();
  if (!trimmed) return fallback;
  if (isHttpUrl(trimmed)) {
    try {
      const parsed = new URL(trimmed);
      const lastSegment = parsed.pathname.split('/').filter(Boolean).pop();
      return lastSegment ? decodeURIComponent(lastSegment) : (displayHostname(trimmed) ?? parsed.hostname);
    } catch {
      return trimmed;
    }
  }
  const parts = trimmed.split(/[/\\]/).filter(Boolean);
  return parts[parts.length - 1] ?? fallback;
}

/** Construct a reader target from a bare file path or URL (used by legacy callers). */
export function fromFilePath(filePath: string, title?: string): ResolvedReaderTarget {
  const trimmed = filePath.trim();
  const web = isHttpUrl(trimmed);
  const fileName = title?.trim() || fileNameFromPathOrUrl(trimmed);
  return {
    source: {
      documentId: web ? `web:${trimmed}` : trimmed,
      vaultDocumentId: null,
      chunkId: web ? `web:${trimmed}` : `${trimmed}#0`,
      fileName,
      filePath: trimmed,
      mimeType: resolveMimeType(null, trimmed, web ? 'web' : 'document'),
      category: web ? 'web' : 'document',
      content: '',
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: new Date(0).toISOString(),
    },
    locator: null,
  };
}

/** Library (`FileBrowser`) document -> unified reader target. */
export function fromDocumentMetadata(doc: DocumentMetadata): ResolvedReaderTarget {
  const web = doc.web;
  return {
    source: {
      documentId: doc.id,
      vaultDocumentId: doc.id,
      chunkId: `${doc.id}#0`,
      fileName: doc.fileName || fileNameFromPathOrUrl(doc.filePath),
      filePath: doc.filePath,
      mimeType: resolveMimeType(doc.fileType, doc.filePath, doc.category),
      category: doc.category || (web ? 'web' : 'document'),
      content: '',
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: doc.modifiedAt || doc.indexedAt || new Date(0).toISOString(),
    },
    locator: null,
  };
}

function joinCorpusPath(rootPath: string | null, entryPath: string, sourceId: string): string {
  const cleanedEntry = entryPath.replace(/^\/+/, '');
  if (rootPath) {
    const cleanedRoot = rootPath.replace(/[/\\]+$/, '');
    return cleanedEntry ? `${cleanedRoot}/${cleanedEntry}` : cleanedRoot;
  }
  return `corpus:${sourceId}/${cleanedEntry}`;
}

/**
 * Unified `CorpusSource` entry (optionally from a search hit) -> unified reader target.
 *
 * Carries capability-gated `corpusRef` metadata so the reader streams text/bytes
 * through the corpus plugin without widening `AllowedRoots` or `asset://` scope.
 */
export function fromCorpusEntry(
  corpusSource: CorpusSourceDto,
  entry: CorpusEntryDto,
  hit?: CorpusSearchHitDto,
): ResolvedReaderTarget {
  const entryPath = entry.path.replace(/^\/+/, '');
  const filePath = joinCorpusPath(corpusSource.rootPath, entryPath, corpusSource.id);
  const fileName = entry.name || fileNameFromPathOrUrl(entryPath);
  const documentId = `corpus:${corpusSource.id}:${entryPath}`;
  const line = hit?.startLine ?? null;
  const chunkId = line !== null ? `${documentId}#L${line}` : `${documentId}#0`;
  const snippet = hit?.snippet?.trim() ?? '';
  const lineLabel =
    hit?.startLine != null
      ? hit.endLine != null && hit.endLine !== hit.startLine
        ? `L${hit.startLine}–L${hit.endLine}`
        : `L${hit.startLine}`
      : undefined;

  const source: SourceWithMetadata = {
    documentId,
    chunkId,
    fileName,
    filePath,
    mimeType: resolveMimeType(entry.extension, entryPath, 'document'),
    category: entry.language || corpusSource.name || 'document',
    content: snippet,
    excerpt: snippet || undefined,
    score: hit ? Math.max(0, hit.score) : 1,
    fileSizeBytes: Math.max(0, entry.sizeBytes ?? 0),
    modifiedAt: entry.modifiedAt ?? new Date(0).toISOString(),
    corpusRef: {
      sourceId: corpusSource.id,
      entryPath,
      rootPath: corpusSource.rootPath,
      line,
      canOpenInExplorer: Boolean(corpusSource.capabilities.openInExplorer && corpusSource.rootPath),
      canRevealInFileManager: Boolean(corpusSource.capabilities.revealInFileManager),
    },
  };

  const locator: PassageLocator | null =
    snippet || lineLabel
      ? {
          text: snippet,
          chunkId,
          label: lineLabel,
        }
      : null;

  return { source, locator };
}

/** Global Search (`SearchInterface`) result -> unified reader target with passage locator. */
export function fromSearchResult(result: SearchResult): ResolvedReaderTarget {
  const meta = result.metadata ?? {};
  const rawPath = (result.path ?? (typeof meta.path === 'string' ? meta.path : '') ?? '').trim();
  const url = typeof meta.url === 'string' && isHttpUrl(meta.url) ? meta.url.trim() : isHttpUrl(rawPath) ? rawPath : null;
  const effectivePath = url ?? rawPath;
  const documentId = (result.documentId ?? result.id ?? effectivePath).trim();
  const category = typeof meta.category === 'string' ? meta.category : url ? 'web' : 'document';
  const fileType = typeof meta.file_type === 'string' ? meta.file_type : null;
  const fileSize = typeof meta.file_size === 'number' && Number.isFinite(meta.file_size) ? meta.file_size : 0;
  const modifiedAt =
    (typeof meta.updated_at === 'string' && meta.updated_at) ||
    (typeof meta.created_at === 'string' && meta.created_at) ||
    new Date(0).toISOString();
  const pageNumber =
    typeof meta.page_number === 'number'
      ? meta.page_number
      : typeof meta.pageNumber === 'number'
        ? meta.pageNumber
        : undefined;
  const section = typeof meta.section === 'string' ? meta.section : undefined;
  const chunkId = result.id || `${documentId}#${result.position ?? 0}`;
  const snippet = (result.content ?? '').trim();

  const source: SourceWithMetadata = {
    documentId: documentId || 'search-result',
    vaultDocumentId: realDocumentId(result.documentId),
    chunkId,
    fileName: result.title?.trim() || (typeof meta.filename === 'string' ? meta.filename : '') || fileNameFromPathOrUrl(effectivePath),
    filePath: effectivePath || documentId,
    mimeType: resolveMimeType(fileType, effectivePath, category),
    category,
    content: snippet,
    excerpt: snippet || undefined,
    highlights: result.highlights,
    section,
    chunkIndex: typeof result.position === 'number' ? result.position : undefined,
    pageNumber,
    score: Number.isFinite(result.score) ? Math.max(0, result.score) : 1,
    fileSizeBytes: Math.max(0, fileSize),
    modifiedAt,
  };

  const locator: PassageLocator | null =
    snippet || pageNumber !== undefined || typeof result.position === 'number'
      ? {
          text: snippet,
          chunkId,
          chunkIndex: typeof result.position === 'number' ? result.position : undefined,
          page: pageNumber,
          highlights: result.highlights,
          label: formatSourceLocation({ section, chunkId, pageNumber }) ?? undefined,
        }
      : null;

  return { source, locator };
}

/** Dashboard (`RecentDocument`) -> unified reader target. */
export function fromRecentDocument(doc: RecentDocument): ResolvedReaderTarget {
  const id = doc.documentId || doc.id;
  const filePath = doc.documentPath || id;
  const web = isHttpUrl(filePath);
  return {
    source: {
      documentId: id,
      vaultDocumentId: realDocumentId(id),
      chunkId: `${id}#0`,
      fileName: doc.documentName || fileNameFromPathOrUrl(filePath),
      filePath,
      mimeType: resolveMimeType(doc.fileType, filePath, web ? 'web' : 'document'),
      category: web ? 'web' : 'document',
      content: '',
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: doc.lastAccessedAt || new Date(0).toISOString(),
    },
    locator: null,
  };
}

/** Flashcard / Study recall citation (`StudySourceDto`) -> unified reader target. */
export function fromStudySource(
  studySource: StudySourceDto,
  conversationId?: string,
): ResolvedReaderTarget {
  const externalUrl = studySource.url?.trim() && isHttpUrl(studySource.url) ? studySource.url.trim() : null;
  const rawPath = studySource.filePath?.trim() || '';
  const effectivePath = externalUrl ?? rawPath;
  const web = Boolean(externalUrl || isHttpUrl(effectivePath));
  const excerpt = studySource.excerpt?.trim() || '';
  const documentId = studySource.documentId?.trim() || (web ? `web:${effectivePath}` : effectivePath || `study-${studySource.citationId}`);
  const chunkId = studySource.chunkId?.trim() || `${documentId}#cite-${studySource.citationId}`;

  const source: SourceWithMetadata = {
    documentId,
    vaultDocumentId: realDocumentId(studySource.documentId),
    chunkId,
    fileName: studySource.fileName?.trim() || fileNameFromPathOrUrl(effectivePath, 'Saved source'),
    filePath: effectivePath || documentId,
    mimeType: resolveMimeType(null, effectivePath, web ? 'web' : 'document'),
    category: web ? 'web' : 'document',
    content: excerpt,
    excerpt: excerpt || undefined,
    score: 1,
    fileSizeBytes: 0,
    modifiedAt: new Date(0).toISOString(),
    citationId: studySource.citationId,
    ...(studySource.support
      ? {
          anchoredBy: [
            {
              occurrence: 0,
              relation: studySource.support.relation,
              anchors: studySource.support.anchors,
            },
          ],
          anchorBase: 0,
        }
      : {}),
    conversationId,
  };

  const locator: PassageLocator | null = excerpt
    ? {
        text: excerpt,
        chunkId,
      }
    : null;

  return { source, locator };
}

/** Chat linked document (`ConversationLinkedDocumentDto`) -> unified reader target. */
export function fromConversationLinkedDocument(
  doc: ConversationLinkedDocumentDto,
  conversationId?: string,
): ResolvedReaderTarget {
  const web = isHttpUrl(doc.filePath) || doc.category.toLowerCase().includes('web');
  return {
    source: {
      documentId: doc.documentId,
      vaultDocumentId: doc.documentId,
      chunkId: `${doc.documentId}#0`,
      fileName: doc.fileName || fileNameFromPathOrUrl(doc.filePath),
      filePath: doc.filePath,
      mimeType: resolveMimeType(doc.fileType, doc.filePath, doc.category),
      category: doc.category || (web ? 'web' : 'document'),
      content: '',
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: doc.lastReferencedAt || doc.indexedAt || new Date(0).toISOString(),
      conversationId,
    },
    locator: null,
  };
}

export interface WebSourceInput {
  url: string;
  title?: string | null;
  label?: string | null;
  excerpt?: string | null;
  content?: string | null;
  fetchedAt?: string | null;
  truncated?: boolean;
}

/**
 * Chat web source or ResearchDeck page -> unified reader target.
 * If the conversation already holds a full `SourceWithMetadata` (with `webSnapshot`)
 * for the same URL, enriches from it so Reader view has the full captured text.
 */
export function fromConversationWebSource(
  web: WebSourceInput,
  conversationId?: string,
  existingSources?: readonly SourceWithMetadata[],
): ResolvedReaderTarget {
  const url = web.url.trim();
  const normalizedTarget = url.toLowerCase().replace(/\/+$/, '');
  const matched = existingSources?.find((candidate) => {
    const candidateUrl = getSourceExternalUrl(candidate) ?? (isHttpUrl(candidate.filePath) ? candidate.filePath : null);
    if (!candidateUrl) return false;
    return candidateUrl.trim().toLowerCase().replace(/\/+$/, '') === normalizedTarget;
  });

  if (matched) {
    return {
      source: {
        ...matched,
        conversationId: conversationId ?? matched.conversationId,
      },
      locator: null,
    };
  }

  const title = web.title?.trim() || web.label?.trim() || fileNameFromPathOrUrl(url, url);
  const fullText = web.content?.trim() || '';
  const excerpt = web.excerpt?.trim() || fullText;

  return {
    source: {
      documentId: `web:${url}`,
      vaultDocumentId: null,
      chunkId: `web:${url}`,
      fileName: title,
      filePath: url,
      mimeType: 'text/html',
      category: 'web',
      content: excerpt,
      excerpt: excerpt || undefined,
      webSnapshot: fullText
        ? {
            url,
            title,
            text: fullText,
            fetchedAt: web.fetchedAt ?? null,
            truncated: Boolean(web.truncated),
          }
        : undefined,
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: web.fetchedAt ?? new Date(0).toISOString(),
      conversationId,
    },
    locator: null,
  };
}

export interface JournalSourceInput {
  documentId?: string | null;
  fileName: string;
  filePath: string;
  excerpt?: string;
  category?: string;
  citationIndex?: number;
}

/** Journal entry source (`EntryFromConversation`) -> unified reader target. */
export function fromJournalSource(
  item: JournalSourceInput,
  conversationId?: string,
  existingSources?: readonly SourceWithMetadata[],
): ResolvedReaderTarget {
  const rawPath = item.filePath.trim();
  const pathFromUri = rawPath.startsWith('file://')
    ? decodeURIComponent(rawPath.replace(/^file:\/\//, ''))
    : rawPath;
  const web = isHttpUrl(pathFromUri) || (item.category ?? '').toLowerCase().includes('web');

  if (web && existingSources?.length) {
    const normalizedTarget = pathFromUri.toLowerCase().replace(/\/+$/, '');
    const matched = existingSources.find((candidate) => {
      const candidateUrl = getSourceExternalUrl(candidate) ?? (isHttpUrl(candidate.filePath) ? candidate.filePath : null);
      return candidateUrl?.trim().toLowerCase().replace(/\/+$/, '') === normalizedTarget;
    });
    if (matched) {
      const excerpt = item.excerpt?.trim() || matched.excerpt || matched.content;
      return {
        source: {
          ...matched,
          excerpt: excerpt || matched.excerpt,
          citationId: item.citationIndex ?? matched.citationId,
          conversationId: conversationId ?? matched.conversationId,
        },
        locator: excerpt ? { text: excerpt, chunkId: matched.chunkId } : null,
      };
    }
  }

  const excerpt = item.excerpt?.trim() || '';
  const rawDocumentId = item.documentId?.trim() || '';
  const documentId = rawDocumentId || (web ? `web:${pathFromUri}` : pathFromUri || item.fileName);
  const chunkId = `${documentId}#${item.citationIndex ?? 0}`;

  return {
    source: {
      documentId,
      vaultDocumentId: realDocumentId(rawDocumentId),
      chunkId,
      fileName: item.fileName?.trim() || fileNameFromPathOrUrl(pathFromUri),
      filePath: pathFromUri,
      mimeType: resolveMimeType(null, pathFromUri, item.category ?? (web ? 'web' : 'document')),
      category: item.category || (web ? 'web' : 'document'),
      content: excerpt,
      excerpt: excerpt || undefined,
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: new Date(0).toISOString(),
      citationId: item.citationIndex,
      conversationId,
    },
    locator: excerpt ? { text: excerpt, chunkId } : null,
  };
}

/** Learning Studio library item (`LearningSourceLibraryItemDto`) -> unified reader target. */
export function fromLearningSource(
  item: LearningSourceLibraryItemDto,
  detail?: LearningSourceVersionDto | null,
): ResolvedReaderTarget {
  const version = detail?.version ?? item.activeVersion ?? item.pendingVersion ?? item.versions[0] ?? null;
  const resolvedUrl = version?.resolvedUrl ?? item.requestedUrl ?? (isHttpUrl(item.origin) ? item.origin : null);
  const web = item.kind === 'web' || Boolean(resolvedUrl && isHttpUrl(resolvedUrl));
  const title =
    version?.title?.trim() ||
    item.requestedUrl?.trim() ||
    (item.kind === 'document' ? 'Library document' : 'Saved source');
  const fullText = detail?.fullText?.trim() || version?.excerpt?.trim() || '';
  const acquiredIso = version?.acquiredAt ? new Date(version.acquiredAt).toISOString() : new Date(item.updatedAt).toISOString();
  const filePath = resolvedUrl ?? item.origin;
  const vaultDocumentId = item.kind === 'document' && item.origin ? item.origin : null;
  const documentId = vaultDocumentId ?? (web && resolvedUrl ? `web:${resolvedUrl}` : item.id);

  return {
    source: {
      documentId,
      vaultDocumentId,
      chunkId: version?.id ?? `${documentId}#0`,
      fileName: title,
      filePath,
      mimeType: web ? 'text/html' : resolveMimeType(null, filePath, item.kind),
      category: web ? 'web' : item.kind,
      content: fullText,
      excerpt: version?.excerpt?.trim() || undefined,
      webSnapshot:
        web && fullText
          ? {
              url: resolvedUrl ?? filePath,
              title,
              text: fullText,
              fetchedAt: acquiredIso,
              truncated: Boolean(version?.truncated),
            }
          : undefined,
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: acquiredIso,
    },
    locator: null,
  };
}

/** The web address a lesson's evidence passage was saved from; none when it has no http page. */
export function learningPassageUrl(passage: Pick<LearningEvidencePassageDto, 'url'>): string | null {
  return passage.url?.trim() && isHttpUrl(passage.url) ? passage.url.trim() : null;
}

/** Learning Studio lesson evidence passage (`LearningEvidencePassageDto`) -> unified reader target. A web passage's saved page is its snapshot; its content is the passage, which a reader marks, or the whole text when there is no passage. */
export function fromLearningEvidencePassage(
  passage: LearningEvidencePassageDto,
  citationNumber?: number,
  fullText?: string | null,
): ResolvedReaderTarget {
  const url = learningPassageUrl(passage);
  const web = Boolean(url);
  const passageText = passage.text ?? '';
  const text = passageText.trim() ? passageText : '';
  const savedText = fullText?.trim() ? fullText : '';
  const validCitationNumber =
    typeof citationNumber === 'number' && Number.isInteger(citationNumber) && citationNumber > 0
      ? citationNumber
      : undefined;
  const documentId = url ? `web:${url}` : passage.sourceVersionId || 'passage';
  const chunkId = `${passage.sourceVersionId}:${passage.startByte}-${passage.endByte}`;

  return {
    source: {
      documentId,
      vaultDocumentId: null,
      chunkId,
      fileName:
        passage.title?.trim() ||
        (url
          ? fileNameFromPathOrUrl(url)
          : validCitationNumber !== undefined
            ? `Source ${validCitationNumber}`
            : 'Saved source'),
      filePath: url ?? passage.sourceVersionId,
      mimeType: web ? 'text/html' : 'text/plain',
      category: web ? 'web' : 'document',
      content: text || savedText,
      excerpt: text || undefined,
      webSnapshot:
        web && (savedText || text)
          ? {
              url: url!,
              title: passage.title?.trim() || null,
              text: savedText || text,
              fetchedAt: null,
              truncated: false,
            }
          : undefined,
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: new Date(0).toISOString(),
      ...(validCitationNumber !== undefined ? { citationId: validCitationNumber } : {}),
      anchorBase: web && savedText ? 0 : passage.startByte,
    },
    locator: text
      ? {
          text: text.trim(),
          chunkId,
        }
      : null,
  };
}

export interface LearningSourceVersionReading {
  /** The words a citation quotes from the version; the reader opens on them. */
  quote?: string | null;
  /** The citation's number where the text that cites it numbers them. */
  number?: number;
  /** Backend-verified relation and anchors for this citation. */
  support?: SupportDto | null;
  /** The saved text as it should be read, when that differs from the immutable capture. */
  readerText?: string;
}

/**
 * A Learning Studio saved source version (`LearningSourceVersionDto`) -> unified reader target.
 *
 * Every version is course material, read exactly as saved: an article from its
 * saved text, with no file and no live page behind it. A web version keeps its
 * address only to name the site in the header. The quote, when there is one,
 * is the passage the reader marks.
 */
export function fromLearningSourceVersion(
  detail: Pick<LearningSourceVersionDto, 'sourceId' | 'fullText'> & { version: LearningSourceVersionSummaryDto },
  reading: LearningSourceVersionReading = {},
): ResolvedReaderTarget {
  const { version } = detail;
  const url = version.resolvedUrl?.trim() && isHttpUrl(version.resolvedUrl) ? version.resolvedUrl.trim() : null;
  const text = reading.readerText ?? detail.fullText;
  const quote = reading.quote?.trim() || '';
  const title = version.title?.trim() || (url ? fileNameFromPathOrUrl(url) : 'Saved source');
  const acquired = Number.isFinite(version.acquiredAt) ? new Date(version.acquiredAt).toISOString() : null;
  const chunkId = quote ? `${version.id}#${quoteKey(quote)}` : `${version.id}#0`;

  return {
    source: {
      // `course:` plus the version id, as the backend's course citations are:
      // the saved text, with no file actions and no fetch of the live page.
      documentId: `course:${version.id}`,
      vaultDocumentId: null,
      chunkId,
      fileName: title,
      filePath: '',
      mimeType: 'text/html',
      category: url ? 'web' : 'saved text',
      content: quote,
      excerpt: quote || undefined,
      webSnapshot: {
        url: url ?? '',
        title,
        text,
        fetchedAt: acquired,
        truncated: version.truncated,
      },
      score: 1,
      fileSizeBytes: 0,
      modifiedAt: acquired ?? new Date(0).toISOString(),
      citationId: reading.number,
      ...(reading.support
        ? {
            anchoredBy: [{ occurrence: 0, relation: reading.support.relation, anchors: reading.support.anchors }],
            anchorBase: 0,
          }
        : {}),
    },
    locator: quote ? { text: quote, chunkId } : null,
  };
}

/** A short stable key for a quote, so two quotes from one version are two citations. */
function quoteKey(quote: string): string {
  let hash = 0;
  for (let index = 0; index < quote.length; index += 1) {
    hash = (hash * 31 + quote.charCodeAt(index)) | 0;
  }
  return (hash >>> 0).toString(36);
}
