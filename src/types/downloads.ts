export type DownloadState = 'Pending' | 'Downloading' | 'Paused' | 'Completed' | 'Failed' | 'Cancelled';

export type ChecksumRequest = import('../lib/bindings').ChecksumRequest;

export type StartDownloadRequest = import('../lib/bindings').StartDownloadRequest;

export type DownloadStatus = Omit<import('../lib/bindings').DownloadStatusResponse, 'state'> & { state: DownloadState };

export interface DownloadEvent {
  type: 'started' | 'progress' | 'paused' | 'resumed' | 'completed' | 'failed' | 'cancelled';
  id: string;
  // Started event fields
  url?: string;
  destination?: string;
  model_name?: string;
  model_id?: string;
  // Progress event fields
  bytes_downloaded?: number;
  total_bytes?: number | null;
  bytes_per_second?: number;
  percentage?: number | null;
  eta_seconds?: number | null;
  // Failed event fields
  error?: string;
  // Completed event fields
  total_bytes_completed?: number;
  elapsed_seconds?: number;
}

export interface DownloadProgressInfo {
  percentage: number;
  bytesDownloaded: number;
  totalBytes: number | null;
  speed: number;
  etaSeconds: number | null;
  state: DownloadState;
}

export interface AggregatedDownload {
  model_id: string;
  model_name: string;
  downloads: DownloadStatus[];
  /** The files whose size is known; 0 when none is. */
  total_bytes: number;
  bytes_downloaded: number;
  /** `null` while no file's size is known. */
  percentage: number | null;
  /** What the running files transfer together. */
  bytes_per_second: number;
  /** For everything still to transfer, at that speed; `null` when it cannot be told. */
  eta_seconds: number | null;
  state: DownloadState;
  error_message: string | null;
}
