import { useCallback, useMemo, useRef, useState } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { useRenameConversation } from '@/features/chat';
import { tutorChatsKey } from '@/features/learning/api/learningQueryKeys';
import { getErrorMessage } from '@/lib/errorUtils';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { unwrapApiResult as unwrap } from '@/types/api/result';
import type { Conversation } from '@/types/conversation';

export interface TutorChats {
  chats: Conversation[];
  /** The chat the shared chat shows: the one picked, else the first listed. */
  active: Conversation | null;
  /** True while a new chat is being made. */
  creating: boolean;
  error: string | null;
  select: (_id: string) => void;
  /** Starts a chat on the course, and on a lesson when it is opened from one. */
  create: (_lesson?: { id: string; title: string }) => Promise<void>;
  rename: (_id: string, _title: string) => Promise<boolean>;
  remove: (_id: string) => Promise<boolean>;
}

function chatTitle(courseTitle: string, lessonTitle?: string): string {
  const stamp = new Date().toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  return `${lessonTitle ?? courseTitle} · ${stamp}`;
}

/**
 * The tutor chats of a course, and which of them the shared chat shows. Keeps
 * the selected tutor chat in local state (projected into `<ChatPanel />` via
 * `ScopedConversationProvider`), and makes a new one through the backend
 * rather than the chat controller, so Studio Tutor never touches `/chat`'s
 * `activeConversationId` or the files staged in its composer. The backend makes
 * the chat already bound to its course in one call: a refused chat is never
 * made, so there is nothing to clean up.
 */
export function useTutorChats(programId: string, courseTitle: string): TutorChats {
  const api = useApi();
  const queryClient = useQueryClient();
  const deleteConversation = useConversationsStore((state) => state.deleteConversation);
  const rename = useRenameConversation();
  const [selectedByProgram, setSelectedByProgram] = useState<Record<string, string | null>>({});
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const creatingRef = useRef(false);

  const chatsQuery = useQuery({
    queryKey: tutorChatsKey(programId),
    queryFn: async () => {
      const result = await api.listConversationsExplorer({
        spaceId: null,
        programId,
        query: null,
        savedOnly: null,
        bookmarkedOnly: null,
        pinnedOnly: null,
        hasMessageBookmarks: null,
        includeArchived: null,
        limit: null,
        offset: null,
      });
      if (!result.ok) throw new Error(result.error);
      return result.data.conversations as Conversation[];
    },
    staleTime: 15_000,
  });
  const chats = useMemo(() => chatsQuery.data ?? [], [chatsQuery.data]);
  const explicitId = selectedByProgram[programId] ?? null;
  const active = useMemo(() => {
    if (explicitId) {
      const picked = chats.find((chat) => chat.id === explicitId);
      if (picked) return picked;
    }
    return chats[0] ?? null;
  }, [chats, explicitId]);

  const create = useCallback(async (lesson?: { id: string; title: string }) => {
    if (creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    setError(null);
    try {
      const chat: Conversation = unwrap(await api.createTutorChat({
        programId,
        lessonId: lesson?.id ?? null,
        title: chatTitle(courseTitle, lesson?.title),
      }));
      // Seeded so the chat shows before the list refetch lands.
      queryClient.setQueryData(conversationKeys.detail(chat.id), chat);
      queryClient.setQueryData(conversationKeys.messages(chat.id), []);
      queryClient.setQueryData<Conversation[]>(tutorChatsKey(programId), (current) =>
        [chat, ...(current ?? []).filter((item) => item.id !== chat.id)]);
      setSelectedByProgram((prev) => ({ ...prev, [programId]: chat.id }));
      await queryClient.invalidateQueries({ queryKey: conversationKeys.lists });
    } catch (cause) {
      setError(getErrorMessage(cause));
    } finally {
      creatingRef.current = false;
      setCreating(false);
    }
  }, [api, courseTitle, programId, queryClient]);

  const select = useCallback((id: string) => {
    setError(null);
    setSelectedByProgram((prev) => ({ ...prev, [programId]: id }));
  }, [programId]);

  const remove = useCallback(async (id: string) => {
    const removed = await deleteConversation(id);
    if (removed) {
      setSelectedByProgram((prev) => (prev[programId] === id ? { ...prev, [programId]: null } : prev));
      await queryClient.invalidateQueries({ queryKey: tutorChatsKey(programId) });
    }
    return removed;
  }, [deleteConversation, programId, queryClient]);

  return {
    chats,
    active,
    creating,
    error: error ?? (chatsQuery.isError ? chatsQuery.error.message : null),
    select,
    create,
    rename,
    remove,
  };
}
