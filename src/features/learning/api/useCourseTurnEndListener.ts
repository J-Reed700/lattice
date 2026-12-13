import { useEffect } from 'react';

import { type QueryClient, useQueryClient } from '@tanstack/react-query';

import { listenForTurnEnds } from '@/features/chat/hooks/useTurnEnds';
import { LEARNING_TANGENTS_ROOT, TUTOR_CHATS_ROOT } from '@/features/learning/api/learningQueryKeys';
import type { LearningTangentDto } from '@/lib/bindings';
import { conversationKeys } from '@/shared/conversations/conversationKeys';
import type { Conversation } from '@/types/conversation';

/** The tangent the conversation is, as a cached list of course tangents has it. */
function tangentOf(client: QueryClient, conversationId: string): LearningTangentDto | undefined {
  return client
    .getQueriesData<LearningTangentDto[]>({ queryKey: LEARNING_TANGENTS_ROOT })
    .flatMap(([, tangents]) => tangents ?? [])
    .find((tangent) => tangent.conversationId === conversationId);
}

/** The course the conversation is a tutor chat of, as its cached detail or a cached list of tutor chats has it. */
function tutorCourseOf(client: QueryClient, conversationId: string): string | null {
  const detail = client.getQueryData<Conversation>(conversationKeys.detail(conversationId));
  if (detail?.programId) return detail.programId;
  const listed = client
    .getQueriesData<Conversation[]>({ queryKey: TUTOR_CHATS_ROOT })
    .flatMap(([, chats]) => chats ?? [])
    .find((chat) => chat.id === conversationId);
  return listed?.programId ?? null;
}

/**
 * Reads again what a turn that ended may have changed in its course: the views
 * its tools write, and for a tangent the lists that show it. A conversation of
 * no course changes nothing here. A course chat that was written in was listed
 * or opened first, so its course is in the cache.
 */
async function refreshAfterTurn(client: QueryClient, conversationId: string): Promise<void> {
  const tangent = tangentOf(client, conversationId);
  if (tangent) {
    const { invalidateCourseTurnEffects, invalidateLearningTangents } = await import(
      '@/features/learning/api/learningInvalidation'
    );
    await Promise.all([
      invalidateCourseTurnEffects(client, tangent.programId),
      invalidateLearningTangents(client, tangent.programId),
    ]);
    return;
  }
  const programId = tutorCourseOf(client, conversationId);
  if (programId) {
    const { invalidateCourseTurnEffects } = await import('@/features/learning/api/learningInvalidation');
    await invalidateCourseTurnEffects(client, programId);
  }
}

/**
 * Refreshes a course's views whenever a turn ends in one of its tutor chats or
 * tangents, whichever screen is open or closed meanwhile. Mount once, at the
 * app's root: each mount refreshes every course turn again.
 */
export function useCourseTurnEndListener(): void {
  const client = useQueryClient();
  useEffect(() => listenForTurnEnds((conversationId) => void refreshAfterTurn(client, conversationId)), [client]);
}
