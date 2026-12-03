import { useMemo } from 'react';

import { useQueries } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import {
  type HomeCourse,
  rankHomeCourses,
  resolveCourseLessonContext,
} from '@/features/dashboard/model/homeCourses';
import { learningProgramKey } from '@/features/learning/api/learningQueryKeys';
import { useLearningPrograms } from '@/features/learning/workspace/useLearningStudio';
import { unwrapApiResult } from '@/types/api/result';

/**
 * Top courses for Home backed by Learning Studio's canonical React Query cache
 * (`LEARNING_PROGRAMS_KEY` + `learningProgramKey(id)`), so completions and
 * outline edits invalidate Home immediately.
 */
export function useHomeCourses() {
  const api = useApi();
  const programsQuery = useLearningPrograms();

  const topPrograms = useMemo(
    () => rankHomeCourses(programsQuery.data ?? []),
    [programsQuery.data],
  );

  const detailQueries = useQueries({
    queries: topPrograms.map((program) => ({
      queryKey: learningProgramKey(program.id),
      queryFn: async () => unwrapApiResult(await api.getLearningProgram(program.id)),
    })),
  });

  const courses: HomeCourse[] = useMemo(
    () =>
      topPrograms.map((summary, index) => ({
        summary,
        ...resolveCourseLessonContext(summary, detailQueries[index]?.data),
      })),
    [detailQueries, topPrograms],
  );

  return {
    courses,
    isLoading: programsQuery.isLoading,
    error: programsQuery.error ?? null,
    refetch: programsQuery.refetch,
  };
}
