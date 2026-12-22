import { useEffect } from 'react';

import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import {
  LEARNING_PROGRAMS_KEY,
  LEARNING_QUIZ_FORM_ROOT,
  learningClaimReviewPrefix,
  learningCoursePlanKey,
  learningPlanKey,
  learningProgramKey,
  learningQuizFormKey,
  learningQuizOverviewKey,
} from '@/features/learning/api/learningQueryKeys';
import { useQuizStopStore } from '@/features/learning/quizzes/quizStopStore';
import type VaultAPI from '@/lib/api';
import { isConflict } from '@/lib/apiResult';
import type {
  LearningAssessmentFormDto,
  LearningCurriculumRevisionActionRequestDto,
  DiscardLearningCurriculumRevisionRequestDto,
  LearningPlanDto,
  LearningProgramDto,
  LearningGenerationJobActionRequestDto,
  LearningGenerationJob,
  LearningGenerationJobKind,
  LearningDiagnosticAttemptDto,
  PreviewLearningCurriculumRevisionRequestDto,
  ResetLearningLessonPreparationRequestDto,
  SkipLearningDiagnosticRequestDto,
  StartLearningDiagnosticRequestDto,
  StartLearningLessonsJobsRequestDto,
  SubmitLearningDiagnosticRequestDto,
} from '@/lib/bindings';
import { unwrapApiResult as unwrap, type ApiResult } from '@/types/api/result';

export type CancelLearningGenerationJobRequest = LearningGenerationJobActionRequestDto & {
  formId?: string;
  jobKind?: LearningGenerationJobKind;
};

function newUuid(): string {
  return globalThis.crypto?.randomUUID?.() ?? `op-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}


export { learningPlanKey } from '@/features/learning/api/learningQueryKeys';
export function useLearningPlan(programId: string, preparing = false) {
  const api = useApi();
  const client = useQueryClient();
  const query = useQuery<LearningPlanDto>({
    queryKey: learningPlanKey(programId),
    queryFn: async () => unwrap(await api.getLearningPlan(programId)),
    enabled: Boolean(programId),
    staleTime: 3_000,
    refetchInterval: (query) => preparing || query.state.data?.jobs?.some((job) => ['pending', 'running'].includes(job.status)) ? 2_000 : false,
    refetchIntervalInBackground: true,
    refetchOnMount: 'always',
    retry: false,
  });
  const revision = query.data?.programRevision;
  useEffect(() => {
    if (revision === undefined) return;
    const program = client.getQueryData<LearningProgramDto>(learningProgramKey(programId));
    if (program && program.summary.revision !== revision) {
      // Publication can finish while a different job is shown in the progress
      // panel. Reconcile from the saved plan, independently of that selection.
      void client.invalidateQueries({ queryKey: learningProgramKey(programId) });
      void client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
    }
  }, [client, programId, revision]);
  return query;
}
function usePlanMutation<TRequest>(mutation: (request: TRequest) => ReturnType<typeof VaultAPI.getLearningPlan>, changesProgram = false) {
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: TRequest) => unwrap(await mutation(request)),
    onSuccess: async (plan) => {
      client.setQueryData(learningPlanKey(plan.programId), plan);
      if (changesProgram) {
        await Promise.all([
          client.invalidateQueries({ queryKey: learningProgramKey(plan.programId) }),
          client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY }),
          client.invalidateQueries({ queryKey: learningCoursePlanKey(plan.programId) }),
        ]);
      }
    },
  });
}
function usePlanRefreshMutation<TRequest, TResult>(mutation: (request: TRequest) => Promise<ApiResult<TResult>>) {
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: TRequest) => unwrap(await mutation(request)),
    onSuccess: async (_result, request) => {
      const programId = (request as { programId: string }).programId;
      await client.invalidateQueries({ queryKey: learningPlanKey(programId) });
    },
  });
}
export const usePreviewLearningCurriculumRevision = () => {
  const api = useApi();
  return usePlanMutation<PreviewLearningCurriculumRevisionRequestDto>(api.previewLearningCurriculumRevision);
};
export const useAcceptLearningCurriculumRevision = () => {
  const api = useApi();
  return usePlanMutation<LearningCurriculumRevisionActionRequestDto>(api.acceptLearningCurriculumRevision, true);
};
export const useDiscardLearningCurriculumRevision = () => {
  const api = useApi();
  return usePlanMutation<DiscardLearningCurriculumRevisionRequestDto>(api.discardLearningCurriculumRevision);
};
export const useStartLearningDiagnostic = () => {
  const api = useApi();
  return usePlanRefreshMutation<StartLearningDiagnosticRequestDto, LearningDiagnosticAttemptDto>(api.startLearningDiagnostic);
};
export const useSubmitLearningDiagnostic = () => {
  const api = useApi();
  return usePlanRefreshMutation<SubmitLearningDiagnosticRequestDto, LearningDiagnosticAttemptDto>(api.submitLearningDiagnostic);
};
export const useSkipLearningDiagnostic = () => {
  const api = useApi();
  return usePlanRefreshMutation<SkipLearningDiagnosticRequestDto, LearningDiagnosticAttemptDto>(api.skipLearningDiagnostic);
};
export const useCancelLearningGenerationJob = () => {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: CancelLearningGenerationJobRequest) => {
      const { operationId, programId, jobId, expectedRevision } = request;
      try {
        return unwrap(await api.cancelLearningGenerationJob({ operationId, programId, jobId, expectedRevision }));
      } catch (error) {
        if (!isConflict(error)) throw error;
        const fresh = unwrap(await api.getLearningPlan(programId));
        client.setQueryData(learningPlanKey(programId), fresh);
        return unwrap(await api.cancelLearningGenerationJob({
          operationId: newUuid(),
          programId,
          jobId,
          expectedRevision: fresh.programRevision,
        }));
      }
    },
    onSuccess: async (cancelledJob, request) => {
      const isGrading =
        request.jobKind === 'quiz_grading'
        || cancelledJob?.kind === 'quiz_grading'
        || Boolean(request.formId);
      const invalidations: Array<Promise<void>> = [
        client.invalidateQueries({ queryKey: learningPlanKey(request.programId) }),
        client.invalidateQueries({ queryKey: learningProgramKey(request.programId) }),
        client.invalidateQueries({ queryKey: learningQuizOverviewKey(request.programId) }),
      ];

      if (isGrading) {
        const stopStore = useQuizStopStore.getState();
        const formIds = new Set<string>();
        if (request.formId) formIds.add(request.formId);

        const cachedForms = client.getQueriesData<LearningAssessmentFormDto>({
          queryKey: LEARNING_QUIZ_FORM_ROOT,
        });
        for (const [queryKey, form] of cachedForms) {
          if (form?.programId !== request.programId) continue;
          if (form.id === request.formId || form.submission?.gradingJobId === request.jobId) {
            formIds.add(form.id);
            if (form.submission) {
              client.setQueryData<LearningAssessmentFormDto>(queryKey, {
                ...form,
                submission: { ...form.submission, gradingJobId: null },
              });
            }
          }
        }

        for (const formId of formIds) {
          stopStore.markStopped(formId, request.jobId);
          invalidations.push(client.invalidateQueries({ queryKey: learningQuizFormKey(formId) }));
        }
        if (formIds.size === 0) {
          invalidations.push(client.invalidateQueries({ queryKey: LEARNING_QUIZ_FORM_ROOT }));
        }
      }

      await Promise.all(invalidations);
    },
  });
};
export const useRetryLearningGenerationJob = () => {
  const api = useApi();
  return usePlanRefreshMutation<LearningGenerationJobActionRequestDto, LearningGenerationJob>(api.retryLearningGenerationJob);
};
export const usePrioritizeLearningGenerationJob = () => {
  const api = useApi();
  return usePlanRefreshMutation<LearningGenerationJobActionRequestDto, LearningGenerationJob>(api.prioritizeLearningGenerationJob);
};
export const usePrepareLearningLessons = () => {
  const api = useApi();
  return usePlanRefreshMutation<StartLearningLessonsJobsRequestDto, LearningGenerationJob[]>(api.prepareLearningLessons);
};
export const useResetLearningLessonPreparation = () => {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: ResetLearningLessonPreparationRequestDto) =>
      unwrap(await api.resetLearningLessonPreparation(request)),
    onSuccess: async (result, request) => {
      client.setQueryData<LearningPlanDto>(learningPlanKey(request.programId), (prev) =>
        prev ? { ...prev, programRevision: Math.max(prev.programRevision, result.programRevision) } : prev,
      );
      await Promise.all([
        client.invalidateQueries({ queryKey: learningPlanKey(request.programId) }),
        client.invalidateQueries({ queryKey: learningProgramKey(request.programId) }),
        client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY }),
        client.invalidateQueries({ queryKey: learningClaimReviewPrefix(request.programId) }),
      ]);
    },
  });
};
