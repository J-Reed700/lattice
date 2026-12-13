import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';

export interface ConversationListParams {
  spaceId: string | null;
  filterMode: ConversationsState['filterMode'];
  searchQuery: string;
}

export const conversationKeys = {
  all: ['conversations'] as const,
  lists: ['conversations', 'list'] as const,
  allTangents: ['conversations', 'tangents'] as const,
  tangents: (parentId: string) => ['conversations', 'tangents', parentId] as const,
  /**
   * The tangents on code, a file's at a time. Whatever deletes a conversation
   * or makes a tangent one refreshes the prefix, so no gutter keeps a mark for
   * a tangent that is gone.
   */
  codeTangents: ['conversations', 'code-tangents'] as const,
  codeTangentsOf: (root: string, path: string) => ['conversations', 'code-tangents', root, path] as const,
  /**
   * How many tangents each file of a repository has, for the lists of files.
   * Under `codeTangents`, so whatever refreshes a file's list refreshes these.
   */
  codeTangentSummariesOf: (root: string) => ['conversations', 'code-tangents', 'summaries', root] as const,
  /** Every list of course tangents; under `conversations` so renaming updates them too. */
  learningTangents: ['conversations', 'learning-tangents'] as const,
  list: (params: ConversationListParams) => ['conversations', 'list', params] as const,
  detail: (id: string) => ['conversations', 'detail', id] as const,
  messages: (id: string) => ['conversations', 'messages', id] as const,
  allBookmarks: ['conversations', 'bookmarks'] as const,
  sidebarBookmarks: ['conversations', 'bookmarks', 'sidebar'] as const,
  bookmarks: (id: string, query = '') => ['conversations', 'bookmarks', id, query] as const,
  linkedDocuments: (id: string) => ['conversations', 'linked-documents', id] as const,
  webSources: (id: string) => ['conversations', 'web-sources', id] as const,
  memberships: (documentId: string) => ['conversations', 'memberships', documentId] as const,
};
