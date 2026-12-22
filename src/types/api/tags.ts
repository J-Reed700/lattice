/**
 * Tags API Types
 *
 * Type definitions for tagging functionality backed by `bindings.ts`.
 */

export type Tag = import('../../lib/bindings').TagDto;

export type TagDto = import('../../lib/bindings').TagDto;

export interface RemoveTagFromDocumentRequest {
  documentId: string;
  tagId: string;
}

export interface GetDocumentTagsRequest {
  documentId: string;
}

export interface ListTagsResponse {
  tags: Tag[];
}

export interface DocumentTagsResponse {
  documentId: string;
  tags: Tag[];
}
