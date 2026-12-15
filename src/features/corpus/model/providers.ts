import type { CorpusSourceId } from '@/types/corpus';

/**
 * The provider ids the backend registers corpus sources under: each adapter's
 * `PROVIDER_ID` (`features/explorer/corpus_adapter.rs`,
 * `features/file/corpus_adapter.rs`). Provider errors and source ids carry them.
 */
export const CORPUS_PROVIDER = {
  explorer: 'explorer',
  library: 'library',
} as const;

/**
 * The provider half of a `provider:key` source id, split at the first colon as
 * the backend's `CorpusSourceId` does (a key may itself contain colons).
 */
export function corpusSourceProvider(sourceId: CorpusSourceId): string {
  const colon = sourceId.indexOf(':');
  return colon === -1 ? sourceId : sourceId.slice(0, colon);
}
