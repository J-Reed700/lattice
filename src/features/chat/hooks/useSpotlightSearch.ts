import { useQuery } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { VaultAPI, type ApiClient } from '@/lib/api';
import { isBoundChat } from '@/shared/conversations/boundChats';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { ConversationDto, ConversationMessageBookmarkDto } from '@/types';

/**
 * Conversations and bookmarks matching the spotlight query, read while the
 * spotlight is open. A failed read shows as no results.
 */
const NO_CONVERSATIONS: ConversationDto[] = [];
const NO_BOOKMARKS: ConversationMessageBookmarkDto[] = [];
export const SPOTLIGHT_PAGE_SIZE = 50;

async function searchSpotlight(q: string, limit: number, api: ApiClient = VaultAPI) {
  const [conversationsResult, bookmarksResult] = await Promise.all([
    api.listConversationsExplorer({
      spaceId: null,
      query: q || null,
      savedOnly: null,
      bookmarkedOnly: null,
      pinnedOnly: null,
      hasMessageBookmarks: null,
      includeArchived: true,
      limit,
      offset: 0,
    }),
    api.listMessageBookmarks({
      conversationId: null,
      query: q || null,
      limit,
      offset: 0,
    }),
  ]);

  const rawConversations =
    conversationsResult.ok && !Array.isArray(conversationsResult.data)
      ? conversationsResult.data.conversations
      : NO_CONVERSATIONS;
  const rawBookmarks =
    bookmarksResult.ok && !Array.isArray(bookmarksResult.data)
      ? bookmarksResult.data.bookmarks
      : NO_BOOKMARKS;

  return {
    // Bound chats open where they live, never in Chat.
    conversations: rawConversations.filter((conversation) => !isBoundChat(conversation)),
    bookmarks: rawBookmarks,
    hasMore: rawConversations.length >= limit || rawBookmarks.length >= limit,
  };
}

export function useSpotlightSearch(
  debouncedQuery: string,
  isOpen: boolean,
  limit = SPOTLIGHT_PAGE_SIZE,
) {
  const api = useApi();
  const q = debouncedQuery.trim();
  const searchQuery = useQuery({
    queryKey: [...conversationKeys.all, 'spotlight', q, limit] as const,
    queryFn: () => searchSpotlight(q, limit, api),
    enabled: isOpen,
    placeholderData: (previousData, previousQuery) =>
      previousQuery?.queryKey[previousQuery.queryKey.length - 2] === q
        ? previousData
        : undefined,
    // Opening the spotlight again shows the last answer while it is re-read.
    staleTime: 0,
  });

  return {
    isLoading: searchQuery.isLoading,
    isFetchingMore: searchQuery.isFetching && !searchQuery.isLoading,
    hasMore: searchQuery.data?.hasMore ?? false,
    conversations: searchQuery.data?.conversations ?? NO_CONVERSATIONS,
    bookmarks: searchQuery.data?.bookmarks ?? NO_BOOKMARKS,
  };
}
