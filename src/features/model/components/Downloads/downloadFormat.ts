/**
 * Formatting helpers shared by the downloads UI.
 *
 * These deliberately live next to the components that use them: they encode
 * presentation decisions (how to render an unknown total, a stalled speed, a
 * missing ETA) that only matter to the drawer and its indicators.
 */

import type { DownloadState } from '@/types/downloads';
import { formatBytes, formatEta as canonicalFormatEta } from '@/utils/formatters';

/** Bytes-per-second rendered as a transfer rate, e.g. `1.2 MB/s`. */
export function formatSpeed(bytesPerSecond: number): string {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return '—';
  return `${formatBytes(bytesPerSecond, { decimals: 1 })}/s`;
}

/** Seconds remaining rendered compactly, e.g. `3m 20s`. */
export function formatEta(seconds: number | null): string {
  return canonicalFormatEta(seconds, 'compact');
}

/**
 * `downloaded / total` where total is known, otherwise just the downloaded
 * figure. The backend reports `total_bytes: null` for responses with no
 * `Content-Length`, which is common for HF redirects.
 */
export function formatProgressBytes(
  bytesDownloaded: number,
  totalBytes: number | null
): string {
  const downloaded = formatBytes(bytesDownloaded, { decimals: 1 });
  if (totalBytes === null || totalBytes <= 0) return downloaded;
  return `${downloaded} / ${formatBytes(totalBytes, { decimals: 1 })}`;
}

/**
 * A percentage clamped to 0–100, or `null` when the total size is unknown —
 * callers render an indeterminate bar in that case rather than a misleading 0%.
 */
export function normalizePercentage(
  percentage: number | null,
  bytesDownloaded: number,
  totalBytes: number | null
): number | null {
  if (percentage !== null && Number.isFinite(percentage)) {
    return Math.min(100, Math.max(0, percentage));
  }
  if (totalBytes !== null && Number.isFinite(totalBytes) && totalBytes > 0 && Number.isFinite(bytesDownloaded)) {
    return Math.min(100, Math.max(0, (bytesDownloaded / totalBytes) * 100));
  }
  return null;
}

/** Filename portion of a destination path, used as the display label. */
export function basename(destination: string): string {
  const parts = destination.split(/[\\/]/);
  return parts[parts.length - 1] || destination;
}

export const STATE_LABELS: Record<DownloadState, string> = {
  Pending: 'Queued',
  Downloading: 'Downloading',
  Paused: 'Paused',
  Completed: 'Completed',
  Failed: 'Failed',
  Cancelled: 'Cancelled',
};

/** Fill colour for the progress bar per state. */
export const STATE_BAR_CLASS: Record<DownloadState, string> = {
  Pending: 'bg-text-muted',
  Downloading: 'bg-accent',
  Paused: 'bg-text-muted',
  Completed: 'bg-success',
  Failed: 'bg-danger',
  Cancelled: 'bg-text-muted',
};

/** States that represent work still in flight (or resumable). */
export function isActive(state: DownloadState): boolean {
  return state === 'Downloading' || state === 'Pending' || state === 'Paused';
}

/** What a running row says of its transfer: speed and time left, or that neither is known yet. */
export function formatTransfer(bytesPerSecond: number, etaSeconds: number | null): string[] {
  if (!Number.isFinite(bytesPerSecond) || bytesPerSecond <= 0) return ['Waiting for data'];
  const eta = formatEta(etaSeconds);
  return eta === '—' ? [formatSpeed(bytesPerSecond)] : [formatSpeed(bytesPerSecond), `${eta} left`];
}
