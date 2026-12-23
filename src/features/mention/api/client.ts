import { apiCall } from '@/shared/ipc/transport';
import type {
  ApiResult,
  BacklinksResponse,
  GetMentionsForDocumentResult,
} from '@/types';

export const mentionApi = {
  /**
   * Gets all mentions found in a specific document.
   * Returns outgoing links from this document to other entities.
   *
   * @param documentId - Internal document identifier
   * @returns Array of mention objects found in the document
   */
  getMentionsForDocument: async (
    documentId: string,
  ): Promise<ApiResult<GetMentionsForDocumentResult>> =>
    apiCall('get_mentions_for_document', {
      documentId,
    }),

  /**
   * Gets backlinks for a mention (documents that reference it).
   * Returns all documents that mention this entity.
   *
   * @param mentionName - Name of the mention to find backlinks for
   * @returns Array of documents that reference this mention
   */
  getBacklinksForMention: async (
    mentionName: string,
  ): Promise<ApiResult<BacklinksResponse>> =>
    apiCall('get_backlinks_for_mention', {
      mentionName,
    }),
};
