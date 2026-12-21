import type { DownloadStatus } from '@/types/downloads';

/** How far a set of files has come, taken together. */
export interface TransferProgress {
  bytesDownloaded: number;
  /** The files whose size is known; 0 when none is. */
  totalBytes: number;
  /** 0–100 over the files whose size is known, or `null` when none is. */
  percentage: number | null;
  /** The running files' speeds added up. */
  bytesPerSecond: number;
  /** For everything running or queued, or `null` when a size or the speed is unknown. */
  etaSeconds: number | null;
}

const knownSize = (file: DownloadStatus): number | null =>
  file.total_bytes !== null && Number.isFinite(file.total_bytes) && file.total_bytes > 0 ? file.total_bytes : null;

/**
 * Adds files up. A file of unknown size is left out of the percentage rather
 * than counted as empty, which would make a bar run backwards when one joins.
 * Only running files have a speed: a paused one still carries its last.
 */
export function transferProgress(files: readonly DownloadStatus[]): TransferProgress {
  let bytesDownloaded = 0;
  let measured = 0;
  let totalBytes = 0;
  let bytesPerSecond = 0;
  let remaining = 0;
  let remainingKnown = true;

  for (const file of files) {
    const size = knownSize(file);
    bytesDownloaded += file.bytes_downloaded;
    if (size !== null) {
      measured += Math.min(file.bytes_downloaded, size);
      totalBytes += size;
    }
    if (file.state === 'Downloading' && Number.isFinite(file.bytes_per_second)) {
      bytesPerSecond += Math.max(0, file.bytes_per_second);
    }
    if (file.state === 'Downloading' || file.state === 'Pending') {
      if (size === null) remainingKnown = false;
      else remaining += Math.max(0, size - file.bytes_downloaded);
    }
  }

  return {
    bytesDownloaded,
    totalBytes,
    percentage: totalBytes > 0 ? (measured / totalBytes) * 100 : null,
    bytesPerSecond,
    etaSeconds: bytesPerSecond > 0 && remainingKnown ? remaining / bytesPerSecond : null,
  };
}
