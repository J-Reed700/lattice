import type { CorpusListMode, CorpusSourceId } from '@/types/corpus';

export interface CorpusEntriesParams {
  parentPath?: string;
  mode?: CorpusListMode;
  query?: string | null;
  extension?: string | null;
  pageSize?: number;
}

export const corpusKeys = {
  all: ['corpus'] as const,
  sources: ['corpus', 'sources'] as const,
  sourceEntries: (sourceId: CorpusSourceId) => ['corpus', 'entries', sourceId] as const,
  entries: (sourceId: CorpusSourceId, params: CorpusEntriesParams = {}) =>
    [
      'corpus',
      'entries',
      sourceId,
      params.mode ?? 'flat',
      params.parentPath ?? '',
      params.query ?? '',
      params.extension ?? '',
    ] as const,
  dir: (sourceId: CorpusSourceId, parentPath: string) =>
    ['corpus', 'dir', sourceId, parentPath] as const,
  entry: (sourceId: CorpusSourceId, path: string) =>
    ['corpus', 'entry', sourceId, path] as const,
  search: (sourceId: CorpusSourceId, query: string, pathPrefix?: string | null) =>
    ['corpus', 'search', sourceId, query, pathPrefix ?? ''] as const,
};
