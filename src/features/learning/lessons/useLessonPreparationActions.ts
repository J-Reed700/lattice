import { useCallback, useState } from 'react';

import {
  useCancelLearningGenerationJob,
  usePrepareLearningLessons,
  usePrioritizeLearningGenerationJob,
  useResetLearningLessonPreparation,
  useRetryLearningGenerationJob,
} from '@/features/learning/curriculum/useLearningPlan';
import type { LearningGenerationJob, LearningGenerationJobKind } from '@/lib/bindings';
import { getErrorMessage } from '@/lib/errorUtils';

export type PendingReset = {
  lessonIds: string[];
  label: string;
};

type JobMutationRequest = {
  operationId: string;
  programId: string;
  jobId: string;
  expectedRevision: number;
  jobKind?: LearningGenerationJobKind;
};

export function useLessonPreparationActions({
  programId,
  programRevision,
  onResetComplete,
}: {
  programId: string;
  programRevision: number;
  onResetComplete: (lessonIds: readonly string[]) => void;
}) {
  const prepareLessons = usePrepareLearningLessons();
  const cancelJob = useCancelLearningGenerationJob();
  const retryJob = useRetryLearningGenerationJob();
  const prioritizeJob = usePrioritizeLearningGenerationJob();
  const resetPreparation = useResetLearningLessonPreparation();

  const [pendingReset, setPendingReset] = useState<PendingReset | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [actionStatus, setActionStatus] = useState<string | null>(null);
  const [busyOperation, setBusyOperation] = useState(false);

  const isMutating =
    busyOperation
    || prepareLessons.isPending
    || cancelJob.isPending
    || retryJob.isPending
    || prioritizeJob.isPending
    || resetPreparation.isPending;

  const resetTransientState = useCallback(() => {
    setPendingReset(null);
    setActionError(null);
    setActionStatus(null);
  }, []);

  const clearActionError = useCallback(() => {
    setActionError(null);
  }, []);

  const runBatchJobAction = useCallback(
    async (
      label: string,
      jobs: LearningGenerationJob[],
      mutate: (request: JobMutationRequest) => Promise<unknown>,
    ) => {
      if (jobs.length === 0 || isMutating) return;
      setBusyOperation(true);
      setActionError(null);
      setActionStatus(`${label}…`);
      try {
        const results = await Promise.allSettled(
          jobs.map((job) =>
            mutate({
              operationId: crypto.randomUUID(),
              programId,
              jobId: job.id,
              expectedRevision: programRevision,
              jobKind: job.kind,
            }),
          ),
        );
        const failures = results.filter((res): res is PromiseRejectedResult => res.status === 'rejected');
        if (failures.length > 0) {
          const firstReason = getErrorMessage(failures[0].reason, 'The action could not be completed.');
          setActionError(
            failures.length === jobs.length
              ? firstReason
              : `${jobs.length - failures.length} of ${jobs.length} succeeded; ${failures.length} failed: ${firstReason}`,
          );
        }
      } finally {
        setActionStatus(null);
        setBusyOperation(false);
      }
    },
    [isMutating, programId, programRevision],
  );

  const handlePrepareLessons = useCallback(
    async (lessonIds: string[], label: string) => {
      if (lessonIds.length === 0 || isMutating) return;
      setBusyOperation(true);
      setActionError(null);
      setActionStatus(label);
      try {
        await prepareLessons.mutateAsync({
          operationId: crypto.randomUUID(),
          programId,
          lessonIds,
          expectedRevision: programRevision,
        });
      } catch (err) {
        setActionError(getErrorMessage(err, 'The action could not be completed.'));
      } finally {
        setActionStatus(null);
        setBusyOperation(false);
      }
    },
    [isMutating, prepareLessons, programId, programRevision],
  );

  const handlePrioritizeJob = useCallback(
    async (job: LearningGenerationJob) => {
      if (isMutating) return;
      setBusyOperation(true);
      setActionError(null);
      setActionStatus('Moving job to front of queue…');
      try {
        await prioritizeJob.mutateAsync({
          operationId: crypto.randomUUID(),
          programId,
          jobId: job.id,
          expectedRevision: programRevision,
        });
      } catch (err) {
        setActionError(getErrorMessage(err, 'The action could not be completed.'));
      } finally {
        setActionStatus(null);
        setBusyOperation(false);
      }
    },
    [isMutating, prioritizeJob, programId, programRevision],
  );

  const handleConfirmReset = useCallback(async () => {
    if (!pendingReset || isMutating) return;
    setBusyOperation(true);
    setActionError(null);
    setActionStatus(
      `Resetting ${pendingReset.lessonIds.length} ${pendingReset.lessonIds.length === 1 ? 'lesson' : 'lessons'}…`,
    );
    try {
      await resetPreparation.mutateAsync({
        operationId: crypto.randomUUID(),
        programId,
        lessonIds: pendingReset.lessonIds,
        expectedRevision: programRevision,
      });
      onResetComplete(pendingReset.lessonIds);
      setPendingReset(null);
    } catch (err) {
      setActionError(getErrorMessage(err, 'The action could not be completed.'));
    } finally {
      setActionStatus(null);
      setBusyOperation(false);
    }
  }, [isMutating, onResetComplete, pendingReset, programId, programRevision, resetPreparation]);

  const pauseJobs = useCallback(
    (label: string, jobs: LearningGenerationJob[]) =>
      runBatchJobAction(label, jobs, cancelJob.mutateAsync),
    [cancelJob.mutateAsync, runBatchJobAction],
  );

  const stopJob = useCallback(
    (job: LearningGenerationJob, label: string) =>
      runBatchJobAction(`Stopping ${label}`, [job], cancelJob.mutateAsync),
    [cancelJob.mutateAsync, runBatchJobAction],
  );

  const resumeOrRetryJobs = useCallback(
    (label: string, jobs: LearningGenerationJob[]) =>
      runBatchJobAction(label, jobs, retryJob.mutateAsync),
    [retryJob.mutateAsync, runBatchJobAction],
  );

  return {
    pendingReset,
    setPendingReset,
    actionError,
    clearActionError,
    actionStatus,
    isMutating,
    resetTransientState,
    handlePrepareLessons,
    handlePrioritizeJob,
    handleConfirmReset,
    pauseJobs,
    stopJob,
    resumeOrRetryJobs,
  };
}
