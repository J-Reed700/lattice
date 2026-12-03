import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useHomeCourses } from '@/features/dashboard/hooks/useHomeCourses';
import { coursePercent } from '@/features/dashboard/model/homeCourses';
import { LEARNING_PROGRAMS_KEY, learningProgramKey } from '@/features/learning/api/learningQueryKeys';

const listLearningPrograms = vi.fn();
const getLearningProgram = vi.fn();

vi.mock('@/lib/api', () => {
  const api = {
    listLearningPrograms: () => listLearningPrograms(),
    getLearningProgram: (id: string) => getLearningProgram(id),
  };
  return { VaultAPI: api, default: api };
});

describe('useHomeCourses', () => {
  let client: QueryClient;

  function wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  }

  beforeEach(() => {
    vi.clearAllMocks();
    client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  });

  it('uses canonical learning query keys and skips a completed currentLessonId', async () => {
    listLearningPrograms.mockResolvedValue({
      ok: true,
      data: [
        {
          id: 'p1',
          title: 'Distributed Systems',
          goal: 'Understand consensus',
          status: 'active',
          revision: 1,
          moduleCount: 1,
          lessonCount: 2,
          completedLessons: 1,
          currentLessonId: 'l-done',
          createdAt: 1700000100,
        },
      ],
    });
    getLearningProgram.mockResolvedValue({
      ok: true,
      data: {
        summary: {
          id: 'p1',
          title: 'Distributed Systems',
          goal: 'Understand consensus',
          status: 'active',
          revision: 1,
          moduleCount: 1,
          lessonCount: 2,
          completedLessons: 1,
          currentLessonId: 'l-done',
          createdAt: 1700000100,
        },
        modules: [
          {
            id: 'm1',
            title: 'Consensus Protocols',
            summary: '',
            outcomes: [],
            lessons: [
              { id: 'l-done', title: 'Clock Basics', objective: '', estimatedMinutes: 10, preparation: 'ready', blocks: [], completed: true },
              { id: 'l-raft', title: 'Raft Leader Election', objective: '', estimatedMinutes: 18, preparation: 'ready', blocks: [], completed: false },
            ],
          },
        ],
      },
    });

    const { result } = renderHook(() => useHomeCourses(), { wrapper });
    await waitFor(() => expect(result.current.courses[0]?.currentLessonTitle).toBe('Raft Leader Election'));

    expect(result.current.courses[0]).toMatchObject({
      currentLessonId: 'l-raft',
      currentLessonTitle: 'Raft Leader Election',
      currentModuleTitle: 'Consensus Protocols',
      currentLessonMinutes: 18,
    });
    expect(client.getQueryData(LEARNING_PROGRAMS_KEY)).toBeDefined();
    expect(client.getQueryData(learningProgramKey('p1'))).toBeDefined();
  });

  it('surfaces backend failures rather than returning an empty course list', async () => {
    listLearningPrograms.mockResolvedValue({ ok: false, error: 'studio locked' });

    const { result } = renderHook(() => useHomeCourses(), { wrapper });
    await waitFor(() => expect(result.current.error?.message).toBe('studio locked'));
    expect(result.current.courses).toEqual([]);
  });

  it('computes 0% for draft courses regardless of completed lesson counts', () => {
    expect(coursePercent({ status: 'draft', completedLessons: 2, lessonCount: 4 })).toBe(0);
    expect(coursePercent({ status: 'active', completedLessons: 5, lessonCount: 8 })).toBe(63);
  });
});
