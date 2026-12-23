import { apiCall } from '@/shared/ipc/transport';
import type {
  ApiResult,
  WebIngestResponse,
  UrlPreview,
} from '@/types';

export const webApi = {
  /**
   * Fetches preview metadata for a web URL without ingesting it.
   * Useful for validating and showing a preview before import.
   *
   * @param url - Web URL to preview (must be valid HTTP/HTTPS)
   * @returns UrlPreview metadata
   */
  fetchUrlPreview: async (url: string): Promise<ApiResult<UrlPreview>> =>
    apiCall('fetch_url_preview', { url }),

  /**
   * Ingests content from a web URL and adds it to the index.
   * Fetches page, extracts text, generates embeddings, and stores as document.
   *
   * @param url - Web URL to ingest (must be valid HTTP/HTTPS)
   * @returns WebIngestResponse with document ID and metadata
   */
  ingestWebUrl: async (
    url: string,
    options?: { spaceId?: string; conversationId?: string },
  ): Promise<ApiResult<WebIngestResponse>> =>
    apiCall('ingest_web_url', {
      url,

      spaceId: options?.spaceId,

      conversationId: options?.conversationId,
    }),
};
