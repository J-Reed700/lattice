import { useMemo } from 'react';

import { useQuery, useQueryClient } from '@tanstack/react-query';

import { useJobStatus } from '@/features/jobs/api';
import { learningExerciseSessionsKey, learningPracticeBuildJobsKey, learningPracticeDueKey, learningPracticeFitKey } from '@/features/learning/api/learningQueryKeys';
import { useCourseDrills } from '@/features/learning/drills/useCourseDrills';
import {
  isCodingBuildSubject,
  listActivePracticeBuildJob,
  PRACTICE_BUILD_JOB_KIND,
} from '@/features/learning/practice/kinds/program/codingBuildStore';
import { usePracticalWorkspace } from '@/features/learning/practice/practical/usePracticalWorkspace';
import { useLearningPracticeWorkspace } from '@/features/learning/practice/useLearningPractice';
import { getErrorMessage } from '@/lib/errorUtils';

import { buildHistory, pickContinue } from './historyItems';
import { practiceHomeApi } from './practiceHomeApi';
import { practiceProfileQuery } from './practiceProfileQuery';

export function usePracticeProfile(programId: string) {
  const client = useQueryClient();
  const query = useQuery(practiceProfileQuery(programId));
  return {
    profile: query.data,
    loading: query.isPending,
    error: query.isError ? getErrorMessage(query.error) : null,
    retry: () => void query.refetch(),
    reload: async () => (await query.refetch()).data,
    set: (profile: NonNullable<typeof query.data>) => client.setQueryData(practiceProfileQuery(programId).queryKey, profile),
  };
}

/** Which kinds of work the course has. A verdict still being decided is asked for, once, here. */
export function usePracticeFit(programId: string) {
  const query = useQuery({
    queryKey: learningPracticeFitKey(programId),
    queryFn: async () => {
      const fit = await practiceHomeApi.getFit(programId);
      return fit.kinds.some((entry) => entry.fit === 'checking') ? practiceHomeApi.checkFit(programId) : fit;
    },
    enabled: Boolean(programId),
    staleTime: 0,
    retry: false,
  });
  return {
    fit: query.data,
    checking: query.isPending,
    error: query.isError ? getErrorMessage(query.error) : null,
    retry: () => void query.refetch(),
  };
}

export function usePracticeDue(programId: string) {
  const query = useQuery({
    queryKey: learningPracticeDueKey(programId),
    queryFn: () => practiceHomeApi.due(programId),
    enabled: Boolean(programId),
    staleTime: 0,
    retry: false,
  });
  return {
    items: query.data?.items,
    loading: query.isPending,
    error: query.isError ? getErrorMessage(query.error) : null,
    retry: () => void query.refetch(),
  };
}

export function usePracticeBuildJob(programId: string) {
  const client = useQueryClient();
  const query = useQuery({
    queryKey: learningPracticeBuildJobsKey(programId),
    queryFn: () => listActivePracticeBuildJob(programId),
    enabled: Boolean(programId),
    staleTime: 0,
    refetchOnMount: 'always',
    retry: false,
  });
  useJobStatus((job) => {
    if (programId && job.kind === PRACTICE_BUILD_JOB_KIND && isCodingBuildSubject(job.subjectId, programId)) {
      void client.invalidateQueries({ queryKey: learningPracticeBuildJobsKey(programId) });
    }
  });
  return query.data ?? null;
}

/** Coding sessions, simulations, written attempts and drills of a course as one list. */
export function usePracticeHistory(programId: string) {
  const coding = useQuery({
    queryKey: learningExerciseSessionsKey(programId),
    queryFn: () => practiceHomeApi.codingSessions(programId),
    enabled: Boolean(programId),
    staleTime: 0,
    retry: false,
  });
  const practical = usePracticalWorkspace(programId);
  const written = useLearningPracticeWorkspace(programId);
  const drills = useCourseDrills(programId, null);

  const items = useMemo(
    () =>
      buildHistory({
        coding: coding.data ?? [],
        activities: practical.data?.activities ?? [],
        simulations: practical.data?.simulations ?? [],
        attempts: written.data?.sessions ?? [],
        drills: drills.view?.recent ?? [],
      }),
    [coding.data, practical.data, written.data, drills.view],
  );

  const loading = coding.isPending || practical.isPending || written.isPending || (drills.view === null && drills.error === null);
  const failure = coding.error ?? practical.error ?? written.error ?? (drills.error ? new Error(drills.error) : null);

  return {
    items,
    continueItem: pickContinue(items),
    loading,
    error: failure ? getErrorMessage(failure) : null,
    retry: () => {
      void coding.refetch();
      void practical.refetch();
      void written.refetch();
      drills.reload();
    },
  };
}
