import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { JOURNALS_QUERY_KEY, WORKSPACE_NOTES_QUERY_KEY } from '@/features/journal/api/queries';
import { invalidateRecallChanged } from '@/features/learning/api/learningInvalidation';
import { learningMemoryKey } from '@/features/learning/api/learningQueryKeys';
import type {
  EnsureLearningLessonNoteRequestDto,
  LearningCardDraftActionRequestDto,
  LearningMemoryDto,
  ReviewStudyCardRequestDto,
  SaveLearningCardDraftRequestDto,
} from '@/lib/bindings';

function unwrap<T>(result: { ok: true; data: T } | { ok: false; error: string }): T {
  if (!result.ok) throw new Error(result.error);
  return result.data;
}

export function useLearningMemory(programId: string, enabled = true) {
  const api = useApi();
  return useQuery<LearningMemoryDto>({
    queryKey: learningMemoryKey(programId),
    queryFn: async () => unwrap(await api.getLearningMemory(programId)),
    enabled: enabled && Boolean(programId),
    staleTime: 10_000,
  });
}

function useMemoryMutation<TRequest>(mutation: (request: TRequest) => Promise<{ ok: true; data: LearningMemoryDto } | { ok: false; error: string }>) {
  const client = useQueryClient();
  return useMutation({
    // Several memory commands create durable records without an operation ID.
    // An automatic retry after a lost response could duplicate those records;
    // the panels expose an explicit retry with the original local input.
    retry: false,
    mutationFn: async (request: TRequest) => unwrap(await mutation(request)),
    onSuccess: async (memory) => {
      client.setQueryData(learningMemoryKey(memory.programId), memory);
    },
  });
}

export function useEnsureLearningLessonNote() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: EnsureLearningLessonNoteRequestDto) => unwrap(await api.ensureLearningLessonNote(request)),
    onSuccess: async (memory) => {
      client.setQueryData(learningMemoryKey(memory.programId), memory);
      await Promise.all([
        client.invalidateQueries({ queryKey: WORKSPACE_NOTES_QUERY_KEY }),
        client.invalidateQueries({ queryKey: JOURNALS_QUERY_KEY }),
      ]);
    },
  });
}
export function useSaveLearningCardDraft() {
  const api = useApi();
  return useMemoryMutation<SaveLearningCardDraftRequestDto>(api.saveLearningCardDraft);
}
/** An accepted draft is a new card in the course's deck, so the decks, recall and practice due move too. */
export function useAcceptLearningCardDraft() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    // Accepting makes a card; like the other memory commands it is retried only by the learner.
    retry: false,
    mutationFn: async (request: LearningCardDraftActionRequestDto) => unwrap(await api.acceptLearningCardDraft(request)),
    onSuccess: async (memory) => {
      client.setQueryData(learningMemoryKey(memory.programId), memory);
      await invalidateRecallChanged(client);
    },
  });
}
export function useDiscardLearningCardDraft() {
  const api = useApi();
  return useMemoryMutation<LearningCardDraftActionRequestDto>(api.discardLearningCardDraft);
}

export function useReviewLearningStudyCard() {
  const api = useApi();
  const client = useQueryClient();
  return useMutation({
    mutationFn: async (request: ReviewStudyCardRequestDto) => unwrap(await api.reviewStudyCard(request)),
    onSuccess: () => invalidateRecallChanged(client),
  });
}
