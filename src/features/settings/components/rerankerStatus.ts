import type { DownloadPhase } from '@/features/model/utils/downloadPhase';
import type { RerankerStatusDto } from '@/lib/bindings';
import type { AggregatedDownload, DownloadStatus } from '@/types/downloads';


export function formatDownloadSize(bytes: number): string {
  const megabytes = bytes / 1_000_000;
  return megabytes >= 1000
    ? `${(megabytes / 1000).toFixed(1)} GB`
    : `${Math.round(megabytes)} MB`;
}

/**
 * Say what reranking is doing. Search always reranks once the model is on
 * disk; until it is downloaded, results keep their first-stage order.
 */
export function describeReranker(
  status: RerankerStatusDto | undefined,
  phase: DownloadPhase,
  download?: DownloadStatus | AggregatedDownload | null
): string | undefined {
  if (!status) {
    return undefined;
  }
  if (phase === 'ready') {
    return 'Re-scores search results for better relevance.';
  }
  if (phase === 'live' || phase === 'finishing') {
    return 'Turns on automatically once downloaded.';
  }
  if (download?.state === 'Failed') {
    return download.error_message
      ? `Download failed: ${download.error_message}`
      : 'Download failed.';
  }
  return 'Download once to improve search result ranking.';
}
