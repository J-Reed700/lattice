import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { invalidateLearningSourceDependents, invalidateRecallReaders } from '@/features/learning/api/learningInvalidation';
import { learningPortabilityKey, learningRecallKey, learningSemanticSourcesKey, learningSourcesKey } from '@/features/learning/api/learningQueryKeys';
import { CONFLICT_KINDS } from '@/features/learning/portability/conflictPolicies';
import type {
  CreateLearningSourceSelectorRequestDto,
  DecideLearningRecallDuplicateRequestDto,
  DeleteLearningSourceRequestDto,
  LearningPortabilityWorkspaceDto,
  LearningRecallWorkspaceDto,
  LearningSourceSemanticSearchResultDto,
  LearningSourceWorkspaceDto,
  ReimportLearningSourceRequestDto,
  ReviewLearningRecallCardRequestDto,
  SaveLearningRecallCardRequestDto,
  SearchLearningSourcesSemanticallyRequestDto,
} from '@/lib/bindings';
import type { ApiResult } from '@/types';
import { unwrapApiResult as unwrap } from '@/types/api/result';

export function useLearningPortability(programId: string) {
  const api = useApi();
  return useQuery<LearningPortabilityWorkspaceDto>({
    queryKey: learningPortabilityKey(programId),
    queryFn: async () => unwrap(await api.getLearningPortabilityWorkspace(programId)),
    enabled: Boolean(programId), retry: false, staleTime: 3_000,
    // Nothing announces that a course finished preparing, so check while it is.
    refetchInterval: (query) => query.state.data?.exportNotice.blockers.some((kind) => CONFLICT_KINDS[kind].retryable) ? 5_000 : false,
  });
}

export function useLearningRecallV2(programId: string) {
  const api = useApi();
  return useQuery<LearningRecallWorkspaceDto>({
    queryKey: learningRecallKey(programId),
    queryFn: async () => unwrap(await api.getLearningRecallWorkspace(programId)),
    enabled: Boolean(programId), retry: false, staleTime: 2_000,
  });
}

/**
 * A change to one of the course's sources, which answers with the course's
 * source library. The library is cached as it came back, and what reads the
 * sources is read again: the portability workspace holds the library too.
 */
function useSourceChange<TRequest>(programId: string, change: (request: TRequest) => Promise<ApiResult<LearningSourceWorkspaceDto>>) {
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: TRequest) => unwrap(await change(request)),
    onSuccess: async (library) => {
      client.setQueryData(learningSourcesKey(programId), library);
      await Promise.all([
        invalidateLearningSourceDependents(client, programId),
        client.invalidateQueries({ queryKey: learningPortabilityKey(programId) }),
      ]);
    },
  });
}

/**
 * A change to one of the course's recall cards, which answers with the
 * course's Recall workspace: that answer is the workspace now. A recall card
 * is a card of the course's study deck, so the deck and every other view that
 * reads it are read again.
 */
function useRecallChange<TRequest>(programId: string, change: (request: TRequest) => Promise<ApiResult<LearningRecallWorkspaceDto>>) {
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: TRequest) => unwrap(await change(request)),
    onSuccess: async (recall) => {
      client.setQueryData(learningRecallKey(programId), recall);
      await invalidateRecallReaders(client);
    },
  });
}

export const useDeleteLearningSourceV2 = (programId: string) => {
  const api = useApi();
  return useSourceChange<DeleteLearningSourceRequestDto>(programId, api.deleteLearningSource);
};
export const useReimportLearningSource = (programId: string) => {
  const api = useApi();
  return useSourceChange<ReimportLearningSourceRequestDto>(programId, api.reimportLearningSource);
};
/**
 * Saves a quote of a source version; the request names its course. No view
 * lists the quotes, so nothing is read again.
 */
export const useCreateLearningSourceSelector = () => {
  const api = useApi();
  return useMutation({
    retry: false,
    mutationFn: async (request: CreateLearningSourceSelectorRequestDto) => unwrap(await api.createLearningSourceSelector(request)),
  });
};
export const useSaveLearningRecallCard = (programId: string) => {
  const api = useApi();
  return useRecallChange<SaveLearningRecallCardRequestDto>(programId, api.saveLearningRecallCard);
};
export const useDecideLearningRecallDuplicate = (programId: string) => {
  const api = useApi();
  return useRecallChange<DecideLearningRecallDuplicateRequestDto>(programId, api.decideLearningRecallDuplicate);
};
export const useReviewLearningRecallCard = (programId: string) => {
  const api = useApi();
  return useRecallChange<ReviewLearningRecallCardRequestDto>(programId, api.reviewLearningRecallCard);
};

export function useSearchLearningSourcesSemantically(request: SearchLearningSourcesSemanticallyRequestDto | null) {
  const api = useApi();
  return useQuery<LearningSourceSemanticSearchResultDto[]>({
    queryKey: learningSemanticSourcesKey(request),
    queryFn: async () => unwrap(await api.searchLearningSourcesSemantically(request!)),
    enabled: Boolean(request?.programId && request.query.trim()),
    placeholderData: (previousData, previousQuery) =>
      request != null &&
      previousQuery?.queryKey[1] === request.programId &&
      previousQuery?.queryKey[2] === request.query
        ? previousData
        : undefined,
    retry: false,
    staleTime: 5_000,
  });
}
