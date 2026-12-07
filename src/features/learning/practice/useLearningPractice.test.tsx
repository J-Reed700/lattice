import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import {
  LEARNING_PRACTICE_SESSION_ROOT,
  learningPracticeDueKey,
  learningPracticeFitKey,
  learningPracticeWorkspaceKey,
} from '@/features/learning/api/learningQueryKeys';
import { useSubmitLearningPracticeAttempt } from '@/features/learning/practice/useLearningPractice';
import type { LearningPracticeWorkspaceDto } from '@/lib/bindings';

describe('usePracticeMutation invalidations', () => {
  it('updates workspace cache and invalidates sessions, due, and fit queries for the mutated program', async () => {
    const workspace = {
      programId: 'program-42',
      sessions: [],
    } as unknown as LearningPracticeWorkspaceDto;
    const submitAttempt = vi.fn().mockResolvedValue({ ok: true, data: workspace });
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });
    const invalidateSpy = vi.spyOn(client, 'invalidateQueries');
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>
        <ApiProvider client={{ submitLearningPracticeAttempt: submitAttempt } as unknown as ApiClient}>
          {children}
        </ApiProvider>
      </QueryClientProvider>
    );

    const { result } = renderHook(() => useSubmitLearningPracticeAttempt(), { wrapper });

    await act(async () => {
      await result.current.mutateAsync({
        operationId: 'op-1',
        programId: 'program-42',
        sessionId: 'session-1',
        expectedRevision: 1,
      });
    });

    expect(client.getQueryData(learningPracticeWorkspaceKey('program-42'))).toEqual(workspace);
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: LEARNING_PRACTICE_SESSION_ROOT });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: learningPracticeDueKey('program-42') });
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: learningPracticeFitKey('program-42') });
  });
});
