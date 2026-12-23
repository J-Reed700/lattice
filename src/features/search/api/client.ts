import type * as Wire from '@/lib/bindings';
import { apiCall, unwrapNestedApiResult } from '@/shared/ipc/transport';
import type {
  SearchOptions,
  SearchResult,
  ApiResult,
  SimilarDocumentDto,
} from '@/types';

function normalizeSearchResult(raw: unknown): SearchResult | null {
  if (
    !isRecord(raw) ||
    typeof raw.id !== 'string' ||
    !raw.id ||
    typeof raw.title !== 'string' ||
    typeof raw.content !== 'string' ||
    typeof raw.score !== 'number' ||
    !Number.isFinite(raw.score)
  ) {
    return null;
  }

  const { id, title, content, score } = raw;

  return {
    id,
    title,
    content,
    score,
    path: (raw.path as string | null | undefined) ?? null,
    documentId:
      (raw.documentId as string | null | undefined) ??
      (raw.document_id as string | null | undefined) ??
      null,
    position: (raw.position as number | null | undefined) ?? null,
    vectorScore:
      (raw.vectorScore as number | null | undefined) ??
      (raw.vector_score as number | null | undefined) ??
      null,
    bm25Score:
      (raw.bm25Score as number | null | undefined) ??
      (raw.bm25_score as number | null | undefined) ??
      null,
    vectorRank:
      (raw.vectorRank as number | null | undefined) ??
      (raw.vector_rank as number | null | undefined) ??
      null,
    bm25Rank:
      (raw.bm25Rank as number | null | undefined) ??
      (raw.bm25_rank as number | null | undefined) ??
      null,
    metadata: (raw.metadata as Record<string, unknown> | undefined) ?? {},
    highlights: Array.isArray(raw.highlights)
      ? (raw.highlights as string[])
      : undefined,
  };
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null;
}

function extractSearchResults(payload: unknown): SearchResult[] | null {
  if (Array.isArray(payload)) {
    const results = payload.map(normalizeSearchResult);
    return results.every((item): item is SearchResult => item !== null)
      ? results
      : null;
  }

  if (!isRecord(payload)) {
    return null;
  }

  if (payload.ok === true && 'data' in payload) {
    return extractSearchResults(payload.data);
  }

  if (Array.isArray(payload.results)) {
    return extractSearchResults(payload.results);
  }

  if (Array.isArray(payload.data)) {
    return extractSearchResults(payload.data);
  }

  return null;
}

function unwrapSearchResults(
  response: ApiResult<unknown>,
  fallbackError: string,
): ApiResult<SearchResult[]> {
  const unwrapped = unwrapNestedApiResult<unknown>(response, fallbackError);
  if (!unwrapped.ok) {
    return unwrapped;
  }

  const data = extractSearchResults(unwrapped.data);
  return data === null
    ? { ok: false, error: `${fallbackError}: invalid search response` }
    : { ok: true, data };
}
export const searchApi = {
  /**
   * Searches indexed documents using configurable search options.
   * Supports semantic search via embeddings, with optional filters and ranking.
   *
   * @param options - Search configuration including query, limit, filters, and mode
   * @returns Array of search results with content, metadata, and similarity scores
   *
   * @example
   * const result = await VaultAPI.searchDocuments({
   *   query: 'machine learning',
   *   limit: 10,
   *   filters: { tags: ['ai'] }
   * });
   */
  searchDocuments: async (
    options: SearchOptions,
  ): Promise<ApiResult<SearchResult[]>> => {
    const raw = await apiCall('search_documents', {
      options: {
        query: options.query,
        limit: options.limit ?? null,
        filter: options.filter ?? null,
        searchMode: options.searchMode ?? null,
      },
    });
    return unwrapSearchResults(raw, 'Document search failed');
  },

  /**
   * Executes hybrid search combining semantic and keyword matching.
   * Merges results from embeddings and FTS5, reranked by combined score.
   *
   * @param query - Search query text
   * @param limit - Maximum number of results to return (optional)
   * @param searchMode - Search strategy: 'semantic', 'keyword', or 'hybrid' (default)
   * @returns Unified array of search results with combined relevance scores
   */
  searchHybrid: async (
    query: string,
    limit?: number,
    searchMode?: 'semantic' | 'keyword' | 'hybrid',
  ): Promise<ApiResult<SearchResult[]>> => {
    const effectiveLimit = limit ?? 10;
    const effectiveSearchMode = searchMode ?? 'hybrid';
    const raw = await apiCall('hybrid_search', {
      args: {
        query,
        limit: effectiveLimit,
        search_mode: effectiveSearchMode,
      },
    });
    const primary = unwrapSearchResults(raw, 'Hybrid search failed');
    if (!primary.ok || primary.data.length > 0) {
      return primary;
    }

    // Fallback: use the unified search command path if the direct hybrid command
    // unexpectedly yields an empty payload shape.
    const fallbackRaw = await apiCall('search_documents', {
      options: {
        query,
        limit: effectiveLimit,
        searchMode: effectiveSearchMode,
        filter: null,
      },
    });
    return unwrapSearchResults(fallbackRaw, 'Hybrid search failed');
  },

  /**
   * Finds documents whose content is closest to a given document.
   *
   * Document-shaped rather than chunk-shaped: the backend picks a representative
   * chunk, searches, and collapses the hits to one row per document, so the
   * caller never has to know a document's chunk ids.
   *
   * @param documentId - The document to find neighbours for
   * @param limit - Maximum number of documents to return (default 6)
   */
  findSimilarDocuments: async (
    documentId: string,
    limit?: number,
  ): Promise<ApiResult<SimilarDocumentDto[]>> =>
    apiCall('find_similar_documents', {
      documentId,
      limit,
    }),

  /**
   * Whether the reranker's model is on disk, and the path its download
   * reports as its destination. Search always reranks once it is; until then
   * it returns its first-stage shortlist.
   */
  getRerankerStatus: async (): Promise<ApiResult<Wire.RerankerStatusDto>> =>
    apiCall('reranker_status'),

  /**
   * Starts the reranker download on the shared download manager and returns
   * the status as soon as it is registered, not when the file lands. Follow
   * it in the download list by the status's `path`.
   */
  downloadReranker: async (): Promise<ApiResult<Wire.RerankerStatusDto>> =>
    apiCall('download_reranker'),

  /**
   * Deletes the reranker's model from disk. Refused while its download runs.
   * Returns the fresh status, now not installed.
   */
  removeReranker: async (): Promise<ApiResult<Wire.RerankerStatusDto>> =>
    apiCall('remove_reranker'),
};
