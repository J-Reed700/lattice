import { useMemo } from 'react';

import type { AggregatedDownload, DownloadState, DownloadStatus } from '@/types/downloads';

import { transferProgress } from '../utils/downloadProgress';

interface AggregatedDownloadsResult {
  aggregated: AggregatedDownload[];
  standalone: DownloadStatus[];
}

/**
 * What a model's files amount to, the most pressing first, as the backend's
 * own batch status has it. A file left cancelled makes the model cancelled, not
 * queued: nothing is waiting to run.
 */
const STATE_PRECEDENCE: readonly DownloadState[] = ['Downloading', 'Failed', 'Paused', 'Pending', 'Cancelled'];

function aggregate(modelId: string, files: DownloadStatus[]): AggregatedDownload {
  const state = STATE_PRECEDENCE.find((candidate) => files.some((file) => file.state === candidate)) ?? 'Completed';
  // A file the reader cancelled is not on its way, so the rest can still reach 100%.
  const wanted = state === 'Cancelled' ? files : files.filter((file) => file.state !== 'Cancelled');
  const progress = transferProgress(wanted);

  return {
    model_id: modelId,
    model_name: files[0].model_name || modelId,
    downloads: files,
    total_bytes: progress.totalBytes,
    bytes_downloaded: progress.bytesDownloaded,
    percentage: progress.percentage,
    bytes_per_second: progress.bytesPerSecond,
    eta_seconds: progress.etaSeconds,
    state,
    error_message:
      state === 'Failed'
        ? files.find((file) => file.state === 'Failed')?.error_message || 'One or more files failed'
        : null,
  };
}

/** Files of one model together, when it has more than one; every other download on its own. */
export function aggregateDownloads(downloads: readonly DownloadStatus[]): AggregatedDownloadsResult {
  const byModel = new Map<string, DownloadStatus[]>();
  const standalone: DownloadStatus[] = [];
  for (const download of downloads) {
    if (!download.model_id) {
      standalone.push(download);
      continue;
    }
    const files = byModel.get(download.model_id);
    if (files) files.push(download);
    else byModel.set(download.model_id, [download]);
  }

  const aggregated: AggregatedDownload[] = [];
  for (const [modelId, files] of byModel) {
    if (files.length > 1) aggregated.push(aggregate(modelId, files));
    else standalone.push(...files);
  }
  return { aggregated, standalone };
}

export function useAggregatedDownloads(downloads: DownloadStatus[]): AggregatedDownloadsResult {
  return useMemo(() => aggregateDownloads(downloads), [downloads]);
}
