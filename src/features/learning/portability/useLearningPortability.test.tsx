import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import {
  STUDY_DECKS_KEY,
  learningMemoryKey,
  learningPortabilityKey,
  learningPracticeDueKey,
  learningProgramKey,
  learningRecallKey,
  learningSourcesKey,
} from '@/features/learning/api/learningQueryKeys';
import { useCreateLearningSourceSelector, useReviewLearningRecallCard } from '@/features/learning/portability/useLearningPortability';
import type { CreateLearningSourceSelectorRequestDto, LearningRecallWorkspaceDto, LearningSourceSelectorDto, ReviewLearningRecallCardRequestDto } from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';
import { ok } from '@/tests/learningStudioFixtures';

const recall = { programId: 'birding', cards: [], duplicates: [], dueCount: 0, schedulerDisclosure: '' } satisfies LearningRecallWorkspaceDto;
const review = { reviewId: 'review-1', programId: 'birding', cardId: 'warbler-song', expectedReviewCount: 2, rating: 'good', selectedOption: null } satisfies ReviewLearningRecallCardRequestDto;
const quote = { operationId: 'op-1', selectorId: 'quote-1', programId: 'birding', sourceId: 'field-guide', sourceVersionId: 'v1', startByte: 0, endByte: 12 } satisfies CreateLearningSourceSelectorRequestDto;

/** The birding course's views, each read once and cached. */
function seeded() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const views = [
    learningRecallKey('birding'),
    learningMemoryKey('birding'),
    STUDY_DECKS_KEY,
    learningPracticeDueKey('birding'),
    learningPortabilityKey('birding'),
    learningSourcesKey('birding'),
    learningProgramKey('birding'),
  ];
  for (const key of views) client.setQueryData(key, {});
  const backend = createTestApi({
    reviewLearningRecallCard: vi.fn(async () => ok(recall)),
    createLearningSourceSelector: vi.fn(async () => ok({ id: 'quote-1' } as LearningSourceSelectorDto)),
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <ApiProvider client={backend}>
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    </ApiProvider>
  );
  const readAgain = () => views.filter((key) => client.getQueryState(key)?.isInvalidated);
  return { client, wrapper, readAgain };
}

describe('useLearningPortability', () => {
  it('keeps the Recall workspace a review answers with, and reads its Notebook, its deck and what is due again, not its portability workspace', async () => {
    const { client, wrapper, readAgain } = seeded();
    const { result } = renderHook(() => useReviewLearningRecallCard('birding'), { wrapper });

    await act(async () => {
      await result.current.mutateAsync(review);
    });

    expect(readAgain()).toEqual([learningMemoryKey('birding'), STUDY_DECKS_KEY, learningPracticeDueKey('birding')]);
    expect(client.getQueryData(learningRecallKey('birding'))).toEqual(recall);
  });

  it('reads nothing again after a quote is saved, since no view lists quotes', async () => {
    const { wrapper, readAgain } = seeded();
    const { result } = renderHook(() => useCreateLearningSourceSelector(), { wrapper });

    await act(async () => {
      await result.current.mutateAsync(quote);
    });

    expect(readAgain()).toEqual([]);
  });
});
