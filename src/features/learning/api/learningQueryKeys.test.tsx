import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi, type Mock } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { invalidateCourseTurnEffects, invalidateLearningSourcesAdded } from '@/features/learning/api/learningInvalidation';
import { useLearningMemory, useReviewLearningStudyCard } from '@/features/learning/memory/useLearningMemory';
import { usePracticeDue } from '@/features/learning/practice/home/usePracticeData';
import { useFlashcardDeck, useFlashcardDecks } from '@/features/learning/recall/flashcards/useFlashcards';
import { useLearningSourceWorkspace } from '@/features/learning/sources/useLearningSources';
import type { LearningMemoryDto, LearningSourceWorkspaceDto, StudyCardDto, StudyDeckDto } from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';

const practice = vi.hoisted(() => ({ due: vi.fn() }));
vi.mock('@/features/learning/practice/home/practiceHomeApi', () => ({ practiceHomeApi: practice }));

function mount<T>(hook: () => T, api: Partial<ApiClient> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>
      <ApiProvider client={createTestApi(api)}>{children}</ApiProvider>
    </QueryClientProvider>
  );
  return { client, ...renderHook(hook, { wrapper }) };
}

/** Mounts a reader, lets it load once, and runs the refresh; the reader must load again. */
async function expectRefresh(load: Mock, isLoaded: () => boolean, refresh: () => Promise<void>) {
  await waitFor(() => expect(isLoaded()).toBe(true));
  expect(load).toHaveBeenCalledTimes(1);
  await refresh();
  await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
}

describe('a refresh reaches the query that reads what it names', () => {
  it('refreshes a mounted source library when sources may have been added, and only that course\'s', async () => {
    const workspace = (programId: string): LearningSourceWorkspaceDto => ({ programId, sources: [], recheck: null });
    const load = vi.fn<ApiClient['getLearningSourceWorkspace']>(async (programId) => ({ ok: true, data: workspace(programId) }));
    const course = mount(() => useLearningSourceWorkspace('course'), { getLearningSourceWorkspace: load });
    await expectRefresh(load, () => course.result.current.isSuccess, () => invalidateLearningSourcesAdded(course.client, 'course'));
    expect(load).toHaveBeenLastCalledWith('course');

    const other = mount(() => useLearningSourceWorkspace('other'), { getLearningSourceWorkspace: load });
    await waitFor(() => expect(other.result.current.isSuccess).toBe(true));
    const loads = load.mock.calls.length;
    await invalidateLearningSourcesAdded(other.client, 'course');
    expect(load).toHaveBeenCalledTimes(loads);
  });

  it('refreshes the due practice of a course when its tutor turn may have changed it', async () => {
    practice.due.mockReset();
    practice.due.mockResolvedValue({ items: [] });
    const course = mount(() => usePracticeDue('course'));
    await expectRefresh(practice.due, () => !course.result.current.loading, () => invalidateCourseTurnEffects(course.client, 'course'));

    const loads = practice.due.mock.calls.length;
    await invalidateCourseTurnEffects(course.client, 'other');
    expect(practice.due).toHaveBeenCalledTimes(loads);
  });

  it('refreshes the study decks when its tutor turn may have changed them', async () => {
    const load = vi.fn<ApiClient['listStudyDecks']>(async () => ({ ok: true, data: [] }));
    const decks = mount(() => useFlashcardDecks(), { listStudyDecks: load });
    await expectRefresh(load, () => decks.result.current.isSuccess, () => invalidateCourseTurnEffects(decks.client, 'course'));
  });

  it('refreshes a mounted course memory after a card is reviewed in the notebook', async () => {
    const memory: LearningMemoryDto = { programId: 'course', journalId: null, lessonNotes: [], studyDeck: null, drafts: [], acceptedCards: [], dueCount: 0 };
    const card: StudyCardDto = {
      id: 'card-1', format: 'question_answer', deckId: 'deck-1', question: 'Why does the tide turn?', answer: 'The sea follows the moon.',
      options: [], correctIndex: 0, explanation: 'Two bulges follow the moon round the planet.',
      source: { chunkId: '', documentId: '', fileName: 'Tide guide', filePath: '', excerpt: 'The moon pulls the sea.', citationId: 1, support: { relation: 'cites', anchors: [{ exact: 'The moon pulls the sea.', span: null }] } },
      topic: 'Tides', dueAt: 0, intervalDays: 1, reviewCount: 0, lapses: 0,
    };
    const load = vi.fn<ApiClient['getLearningMemory']>(async () => ({ ok: true, data: memory }));
    const review = vi.fn<ApiClient['reviewStudyCard']>(async () => ({ ok: true, data: { ...card, reviewCount: 1 } }));
    const course = mount(() => ({ memory: useLearningMemory('course'), review: useReviewLearningStudyCard() }), { getLearningMemory: load, reviewStudyCard: review });
    await waitFor(() => expect(course.result.current.memory.isSuccess).toBe(true));
    expect(load).toHaveBeenCalledTimes(1);

    await act(async () => { await course.result.current.review.mutateAsync({ reviewId: 'review-1', cardId: card.id, expectedReviews: 0, selectedOption: null, rating: 'good' }); });
    await waitFor(() => expect(load).toHaveBeenCalledTimes(2));
  });

  it('refreshes an open study deck when its tutor turn may have changed the cards', async () => {
    const deck: StudyDeckDto = { id: 'deck-1', title: 'Tide tables', focus: 'Reading tides', modelName: 'Selected model', createdAt: 1_790_000_000_000, cards: [] };
    const load = vi.fn<ApiClient['getStudyDeck']>(async () => ({ ok: true, data: deck }));
    const open = mount(() => useFlashcardDeck('deck-1'), { getStudyDeck: load });
    await expectRefresh(load, () => open.result.current.isSuccess, () => invalidateCourseTurnEffects(open.client, 'course'));
  });
});
