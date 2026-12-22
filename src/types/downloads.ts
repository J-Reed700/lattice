export type DownloadState = 'Pending' | 'Downloading' | 'Paused' | 'Completed' | 'Failed' | 'Cancelled';

export type ChecksumRequest = import('../lib/bindings').ChecksumRequest;

export type StartDownloadRequest = import('../lib/bindings').StartDownloadRequest;

export type DownloadStatus = Omit<import('../lib/bindings').DownloadStatusResponse, 'state'> & { state: DownloadState };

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
  total_bytes: number;
  bytes_downloaded: number;
  percentage: number;
  average_speed: number;
  state: DownloadState;
  error_message: string | null;
}
