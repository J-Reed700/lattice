import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { invalidateLearningTangents } from '@/features/learning/api/learningInvalidation';
import { LEARNING_ALL_TANGENTS_KEY, learningCourseTangentsKey } from '@/features/learning/api/learningQueryKeys';
import type {
  CreateLearningTangentRequestDto,
  LearningTangentDto,
} from '@/lib/bindings';
import { unwrapApiResult as unwrap } from '@/types/api/result';

const TANGENTS_STALE_MS = 10_000;

/** The tangents of one course. */
export function useCourseTangents(programId: string) {
  const api = useApi();
  return useQuery<LearningTangentDto[]>({
    queryKey: learningCourseTangentsKey(programId),
    queryFn: async () => unwrap(await api.listLearningTangents(programId)),
    staleTime: TANGENTS_STALE_MS,
  });
}

/** The tangents of every course. */
export function useAllTangents() {
  const api = useApi();
  return useQuery<LearningTangentDto[]>({
    queryKey: LEARNING_ALL_TANGENTS_KEY,
    queryFn: async () => unwrap(await api.listLearningTangents(null)),
    staleTime: TANGENTS_STALE_MS,
  });
}

export function useCreateLearningTangent() {
  const api = useApi();
  const queryClient = useQueryClient();

  return useMutation<
    LearningTangentDto,
    Error,
    CreateLearningTangentRequestDto
  >({
    mutationFn: async (request) => unwrap(await api.createLearningTangent(request)),
    onSuccess: (created) => invalidateLearningTangents(queryClient, created.programId),
  });
}
