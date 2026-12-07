import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook } from '@testing-library/react';
import { expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { learningClaimReviewKey } from '@/features/learning/api/learningQueryKeys';
import { useResetLearningLessonPreparation } from '@/features/learning/curriculum/useLearningPlan';
import type { ResetLearningLessonPreparationResultDto } from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';
import { ok } from '@/tests/learningStudioFixtures';

it('reads again the claim reviews of the course whose lessons were reset, and no other course’s', async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(learningClaimReviewKey('sourdough', 'starter'), {});
  client.setQueryData(learningClaimReviewKey('tide-pools', 'anemones'), {});
  const reset = { resetLessonIds: ['starter'], cancelledJobIds: [], programRevision: 4 } satisfies ResetLearningLessonPreparationResultDto;
  const backend = createTestApi({ resetLearningLessonPreparation: vi.fn(async () => ok(reset)) });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <ApiProvider client={backend}>
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    </ApiProvider>
  );
  const { result } = renderHook(() => useResetLearningLessonPreparation(), { wrapper });

  await act(async () => {
    await result.current.mutateAsync({ operationId: 'reset-1', programId: 'sourdough', lessonIds: ['starter'], expectedRevision: 3 });
  });

  expect(client.getQueryState(learningClaimReviewKey('sourdough', 'starter'))?.isInvalidated).toBe(true);
  expect(client.getQueryState(learningClaimReviewKey('tide-pools', 'anemones'))?.isInvalidated).toBe(false);
});
