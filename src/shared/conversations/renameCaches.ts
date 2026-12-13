import type { Conversation } from '@/types/conversation';

import { conversationKeys } from './conversationKeys';

import type { QueryClient } from '@tanstack/react-query';

interface TitledTangentByConversationId {
  conversationId: string;
  title: string;
  updatedAt?: string;
}

interface TitledTangentById {
  id: string;
  title: string;
}

/**
 * Updates every cached list, detail, and tangent collection holding a
 * conversation's title so renaming from any surface updates every other
 * surface in place.
 */
export function patchRenamedConversationCaches(
  queryClient: QueryClient,
  id: string,
  nextTitle: string,
): void {
  const updatedAt = new Date().toISOString();

  queryClient.setQueriesData<Conversation[]>({ queryKey: conversationKeys.lists }, (current) =>
    current?.map((item) => (item.id === id ? { ...item, title: nextTitle, updatedAt } : item)),
  );
  queryClient.setQueryData<Conversation | null>(conversationKeys.detail(id), (current) =>
    current ? { ...current, title: nextTitle, updatedAt } : current,
  );
  queryClient.setQueriesData<TitledTangentByConversationId[]>(
    { queryKey: conversationKeys.allTangents },
    (current) =>
      current?.map((item) =>
        item.conversationId === id ? { ...item, title: nextTitle, updatedAt } : item,
      ),
  );
  queryClient.setQueriesData<TitledTangentById[]>(
    {
      queryKey: conversationKeys.codeTangents,
      predicate: (query) => query.queryKey[2] !== 'summaries',
    },
    (current) =>
      current?.map((item) => (item.id === id ? { ...item, title: nextTitle } : item)),
  );
  queryClient.setQueriesData<TitledTangentByConversationId[]>(
    { queryKey: conversationKeys.learningTangents },
    (current) =>
      current?.map((item) =>
        item.conversationId === id ? { ...item, title: nextTitle, updatedAt } : item,
      ),
  );
}
