import {
  SourceWithMetadataSchema,
  SourcesArraySchema,
} from '@/types/conversation';
import type { SourceWithMetadata } from '@/types/conversation';

const asTrimmedString = (value: unknown): string =>
  typeof value === 'string' ? value.trim() : '';

export const normalizeChunkExcerpt = (raw: unknown): Record<string, unknown> | null => {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const value = raw as Record<string, unknown>;
  const chunkId = asTrimmedString(value.chunkId ?? value.chunk_id);
  const excerpt = asTrimmedString(value.excerpt);
  if (!chunkId || !excerpt) return null;
  const rawScore = Number(value.score ?? 0);
  return {
    chunkId,
    excerpt,
    section: value.section ?? undefined,
    chunkIndex: value.chunkIndex ?? value.chunk_index ?? undefined,
    pageNumber: value.pageNumber ?? value.page_number ?? undefined,
    score: Number.isFinite(rawScore) && rawScore >= 0 ? rawScore : 0,
    highlights: value.highlights ?? undefined,
  };
};

export const normalizeSource = (raw: unknown): Record<string, unknown> | null => {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null;
  const value = raw as Record<string, unknown>;
  const filePath = asTrimmedString(
    value.filePath ?? value.file_path ?? value.path ?? value.url ?? value.uri,
  );
  const fileName = asTrimmedString(value.fileName ?? value.file_name);
  const documentId = asTrimmedString(value.documentId ?? value.document_id);
  const chunkId = asTrimmedString(value.chunkId ?? value.chunk_id);
  const resolvedPath = filePath || 'unknown://source';
  const resolvedDocumentId = documentId || `source:${resolvedPath}`;
  const rawScore = typeof value.score === 'number' && Number.isFinite(value.score) ? value.score : Number(value.score ?? 0);
  const rawExcerpts = Array.isArray(value.chunkExcerpts)
    ? value.chunkExcerpts
    : (Array.isArray(value.chunk_excerpts) ? value.chunk_excerpts : []);
  const rawCitationId = value.citationId ?? value.citation_id;
  const citationId =
    typeof rawCitationId === 'number' && rawCitationId <= 0 ? undefined : rawCitationId;
  const mimeType =
    asTrimmedString(value.mimeType ?? value.mime_type) || 'text/plain';
  const category =
    asTrimmedString(value.category) ||
    (resolvedPath.startsWith('http') ? 'Web Article' : 'Unknown');
  return {
    documentId: resolvedDocumentId,
    chunkId: chunkId || `${resolvedDocumentId}#chunk`,
    fileName: fileName || resolvedPath,
    filePath: resolvedPath,
    mimeType,
    category,
    content: asTrimmedString(value.content),
    excerpt: typeof value.excerpt === 'string' ? value.excerpt : undefined,
    highlights: value.highlights ?? undefined,
    section: value.section ?? undefined,
    chunkIndex: value.chunkIndex ?? value.chunk_index ?? undefined,
    pageNumber: value.pageNumber ?? value.page_number ?? undefined,
    fromOcr: value.fromOcr ?? value.from_ocr ?? undefined,
    chunkExcerpts: rawExcerpts
      .map(normalizeChunkExcerpt)
      .filter((item): item is Record<string, unknown> => item !== null),
    score: Number.isFinite(rawScore) && rawScore >= 0 ? rawScore : 0,
    fileSizeBytes: value.fileSizeBytes ?? value.file_size_bytes ?? 0,
    modifiedAt: value.modifiedAt ?? value.modified_at ?? '',
    citationId: citationId ?? undefined,
    webSnapshot: value.webSnapshot ?? value.web_snapshot ?? undefined,
    anchoredBy: value.anchoredBy ?? value.anchored_by ?? undefined,
    anchorBase: value.anchorBase ?? value.anchor_base ?? undefined,
  };
};

export const parseSources = (raw: unknown): SourceWithMetadata[] => {
  if (!Array.isArray(raw)) return [];
  const normalized = raw
    .map(normalizeSource)
    .filter((source): source is Record<string, unknown> => source !== null);
  const parsedArray = SourcesArraySchema.safeParse(normalized);
  if (parsedArray.success) return parsedArray.data;
  return normalized.flatMap(source => {
    const parsed = SourceWithMetadataSchema.safeParse(source);
    return parsed.success ? [parsed.data] : [];
  });
};

/** Parses `metadata.sources` from serialized message metadata JSON. */
export const parseMessageMetadataSources = (
  metadata: string | null | undefined,
): SourceWithMetadata[] => {
  if (!metadata) return [];
  try {
    const parsed = JSON.parse(metadata) as unknown;
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return [];
    return parseSources((parsed as Record<string, unknown>).sources);
  } catch {
    return [];
  }
};
