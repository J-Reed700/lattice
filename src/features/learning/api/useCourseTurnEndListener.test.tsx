import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { LEARNING_ALL_TANGENTS_KEY, learningCourseTangentsKey, learningMemoryKey, tutorChatsKey } from '@/features/learning/api/learningQueryKeys';
import { useCourseTurnEndListener } from '@/features/learning/api/useCourseTurnEndListener';
import { useLearningMemory } from '@/features/learning/memory/useLearningMemory';
import type { LearningMemoryDto, LearningTangentDto } from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';
import { ok } from '@/tests/learningStudioFixtures';
import type { Conversation } from '@/types/conversation';

/** A course's Notebook with `dueCount` cards due. */
const notebook = (programId: string, dueCount: number) =>
  ok<LearningMemoryDto>({ programId, journalId: null, lessonNotes: [], studyDeck: null, drafts: [], acceptedCards: [], dueCount });

const tutorChat: Conversation = { id: 'tutor-throwing', title: 'Centering · Nov 1', updatedAt: '2026-11-01T00:00:00Z', programId: 'wheel-throwing' };
const tangent = { conversationId: 'tangent-anemones', programId: 'tide-pools', title: 'Why anemones close' } as LearningTangentDto;

/** A turn under way in `conversationId`, then ended. */
function turnEndsIn(conversationId: string) {
  act(() => conversationUiStore.setState({ inFlightGenerations: new Map([[conversationId, 'request-1']]) }));
  act(() => conversationUiStore.setState({ inFlightGenerations: new Map() }));
}

/** The listener mounted at the app's root, and two courses' Notebooks on screen; no tutor or tangent panel is. */
function mount() {
  let due = 3;
  const getLearningMemory = vi.fn(async (programId: string) => notebook(programId, due));
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <ApiProvider client={createTestApi({ getLearningMemory })}>
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    </ApiProvider>
  );
  const view = renderHook(() => {
    useCourseTurnEndListener();
    return { throwing: useLearningMemory('wheel-throwing'), tides: useLearningMemory('tide-pools') };
  }, { wrapper });
  return {
    client,
    getLearningMemory,
    view,
    /** What the courses' Notebooks will say when next read. */
    setDue(next: number) {
      due = next;
    },
  };
}

afterEach(() => conversationUiStore.setState({ inFlightGenerations: new Map() }));

describe('useCourseTurnEndListener', () => {
  it('reads a course’s Notebook again when a turn ends in one of its tutor chats, with no tutor panel on screen', async () => {
    const app = mount();
    app.client.setQueryData(tutorChatsKey('wheel-throwing'), [tutorChat]);
    await waitFor(() => expect(app.view.result.current.throwing.data?.dueCount).toBe(3));
    await waitFor(() => expect(app.view.result.current.tides.data?.dueCount).toBe(3));

    app.setDue(1);
    turnEndsIn('tutor-throwing');

    await waitFor(() => expect(app.view.result.current.throwing.data?.dueCount).toBe(1));
    expect(app.view.result.current.tides.data?.dueCount).toBe(3);
    expect(app.getLearningMemory.mock.calls).toEqual([['wheel-throwing'], ['tide-pools'], ['wheel-throwing']]);
  });

  it('reads the course and every list of its tangents again when a turn ends in a course tangent', async () => {
    const app = mount();
    app.client.setQueryData(learningCourseTangentsKey('tide-pools'), [tangent]);
    app.client.setQueryData(LEARNING_ALL_TANGENTS_KEY, [tangent]);
    await waitFor(() => expect(app.view.result.current.tides.data?.dueCount).toBe(3));
    await waitFor(() => expect(app.view.result.current.throwing.data?.dueCount).toBe(3));

    app.setDue(2);
    turnEndsIn('tangent-anemones');

    await waitFor(() => expect(app.view.result.current.tides.data?.dueCount).toBe(2));
    expect(app.view.result.current.throwing.data?.dueCount).toBe(3);
    expect(app.client.getQueryState(learningCourseTangentsKey('tide-pools'))?.isInvalidated).toBe(true);
    expect(app.client.getQueryState(LEARNING_ALL_TANGENTS_KEY)?.isInvalidated).toBe(true);
  });

  it('reads nothing again for a turn in a conversation of no course, nor after it is unmounted', async () => {
    const app = mount();
    app.client.setQueryData(tutorChatsKey('wheel-throwing'), [tutorChat]);
    await waitFor(() => expect(app.getLearningMemory).toHaveBeenCalledTimes(2));

    turnEndsIn('soup-recipes');
    await act(async () => {
      await Promise.resolve();
    });
    expect(app.getLearningMemory).toHaveBeenCalledTimes(2);

    app.view.unmount();
    turnEndsIn('tutor-throwing');
    expect(app.client.getQueryState(learningMemoryKey('wheel-throwing'))?.isInvalidated).toBe(false);
  });
});
