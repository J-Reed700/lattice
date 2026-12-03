import { useCallback, useEffect, useMemo, useState } from 'react';

import { preparationState } from '@/features/learning/lessons/lessonPreparationActivity';
import { useReloadWhenPrepared } from '@/features/learning/lessons/LessonPreparationProgress';
import { buildPreparationControlModel } from '@/features/learning/lessons/preparationControlModel';
import { coursePreparationLine, preparationPaceMinutes } from '@/features/learning/lessons/preparationQueue';
import { currentPreparationJobs } from '@/features/learning/lessons/review/claimReviewPresentation';
import type { LearningGenerationJob, LearningProgramDto } from '@/lib/bindings';

function readPrepMinimized(programId: string): boolean {
  try {
    return window.sessionStorage.getItem(`lattice:studio:prep-minimized:${programId}`) === '1';
  } catch {
    return false;
  }
}

function writePrepMinimized(programId: string, minimized: boolean) {
  try {
    if (minimized) window.sessionStorage.setItem(`lattice:studio:prep-minimized:${programId}`, '1');
    else window.sessionStorage.removeItem(`lattice:studio:prep-minimized:${programId}`);
  } catch {
    // Ignore storage access errors in restricted environments
  }
}

function readDismissedPrepJobs(programId: string): Set<string> {
  try {
    const raw = window.sessionStorage.getItem(`lattice:studio:prep-dismissed:${programId}`);
    if (!raw) return new Set();
    const parsed = JSON.parse(raw) as unknown;
    return Array.isArray(parsed)
      ? new Set(parsed.filter((id): id is string => typeof id === 'string'))
      : new Set();
  } catch {
    return new Set();
  }
}

function writeDismissedPrepJobs(programId: string, ids: ReadonlySet<string>) {
  try {
    if (ids.size === 0) window.sessionStorage.removeItem(`lattice:studio:prep-dismissed:${programId}`);
    else window.sessionStorage.setItem(`lattice:studio:prep-dismissed:${programId}`, JSON.stringify([...ids]));
  } catch {
    // Ignore storage access errors in restricted environments
  }
}

export function usePreparationBannerState(
  program: LearningProgramDto,
  planJobs: LearningGenerationJob[],
  preparePending: boolean,
  activeProgram: boolean,
) {
  const programId = program.summary.id;
  const [preparationMinimized, setPreparationMinimizedState] = useState(() => readPrepMinimized(programId));
  const [dismissedJobIds, setDismissedJobIdsState] = useState<Set<string>>(() => readDismissedPrepJobs(programId));

  useEffect(() => {
    setPreparationMinimizedState(readPrepMinimized(programId));
    setDismissedJobIdsState(readDismissedPrepJobs(programId));
  }, [programId]);

  const setPreparationMinimized = useCallback((minimized: boolean) => {
    setPreparationMinimizedState(minimized);
    writePrepMinimized(programId, minimized);
  }, [programId]);

  const dismissPreparationJobs = useCallback((jobIds: string[]) => {
    setDismissedJobIdsState((prev) => {
      const next = new Set([...prev, ...jobIds]);
      writeDismissedPrepJobs(programId, next);
      return next;
    });
  }, [programId]);

  const preparationModel = useMemo(
    () => buildPreparationControlModel(program, planJobs),
    [program, planJobs],
  );
  const activePrimaryJob =
    preparationModel.queue.find((job) => job.status === 'running') ?? preparationModel.queue[0];

  const stoppedRowJob = useMemo(() => {
    const candidates = preparationModel.rows
      .filter((row) =>
        row.job
        && (
          row.status === 'needs_review'
          || row.status === 'paused'
          || (row.status === 'failed' && !dismissedJobIds.has(row.job.id))
        ),
      )
      .map((row) => row.job!);
    candidates.sort((a, b) => b.createdAt - a.createdAt || b.id.localeCompare(a.id));
    return candidates[0];
  }, [preparationModel.rows, dismissedJobIds]);

  const completedFallbackJob = useMemo(() => {
    if (activePrimaryJob || stoppedRowJob) return undefined;
    const completed = currentPreparationJobs(planJobs)
      .filter((job) => !job.endedBy && job.status === 'completed')
      .sort((a, b) => b.createdAt - a.createdAt || b.id.localeCompare(a.id));
    return completed[0];
  }, [activePrimaryJob, stoppedRowJob, planJobs]);

  const preparationJob = activePrimaryJob ?? stoppedRowJob ?? completedFallbackJob;
  const queuedMore = preparationModel.queue.filter((job) => job.id !== preparationJob?.id).length;

  const failedPreparationJobs = useMemo(() => {
    const seen = new Set<string>();
    const jobs: LearningGenerationJob[] = [];
    for (const row of preparationModel.rows) {
      if (
        row.status !== 'failed'
        || !row.job
        || row.job.id === preparationJob?.id
        || dismissedJobIds.has(row.job.id)
        || seen.has(row.job.id)
      ) {
        continue;
      }
      seen.add(row.job.id);
      jobs.push(row.job);
    }
    return jobs;
  }, [preparationModel.rows, preparationJob?.id, dismissedJobIds]);

  const prepBannerState = preparationState(preparationJob, preparePending);
  const hasPreparationBanner = Boolean(
    prepBannerState.held.length > 0
      || prepBannerState.active
      || (preparationJob && preparationJob.status !== 'completed')
      || failedPreparationJobs.length > 0
      || preparePending,
  );

  // Keep refreshing the program when background jobs complete even while the inline banner is minimized.
  useReloadWhenPrepared(
    activeProgram && preparationMinimized ? preparationJob : undefined,
    programId,
  );

  const preparationAttentionCount = activeProgram
    ? preparationModel.counts.active
      + preparationModel.counts.paused
      + preparationModel.counts.failed
      + preparationModel.counts.needs_review
    : 0;

  const courseLine = coursePreparationLine(preparationModel.counts);
  const paceMinutes = preparationPaceMinutes(planJobs);

  return {
    preparationModel,
    preparationJob,
    queuedMore,
    failedPreparationJobs,
    hasPreparationBanner,
    preparationMinimized,
    setPreparationMinimized,
    dismissedJobIds,
    dismissPreparationJobs,
    preparationAttentionCount,
    courseLine,
    paceMinutes,
  };
}
