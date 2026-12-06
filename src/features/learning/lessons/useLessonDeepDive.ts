import { useCallback } from 'react';

import { useMutation, useMutationState, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { invalidateLearningSourcesAdded } from '@/features/learning/api/learningInvalidation';
import { learningSectionDeepDiveKey } from '@/features/learning/api/learningQueryKeys';
import type { DeepenLearningSectionResultDto } from '@/lib/bindings';
import { failureToError } from '@/lib/errorHandling';

/**
 * Writes and saves a deep dive for one section of a course's lesson. The
 * saved deep dive reaches the screen through the refreshed program, so the
 * mutation stays pending until that refresh has finished. The research may
 * also have saved web sources to the course, which the response does not say,
 * so every source view refreshes with it.
 *
 * The request outlives the section's view: a lesson closed or left while its
 * deep dive is being written is still writing it when the learner comes back.
 * So whether one is under way is read from the request, not from the view
 * that started it, and `deepen` sends no second one meanwhile. Why the last
 * one failed is read from the request too, so a learner who comes back sees
 * it. `onSaved` runs only if the view that asked is still there when it is
 * saved.
 */
export function useLessonDeepDive(programId: string, lessonId: string, sectionIndex: number) {
  const api = useApi();
  const client = useQueryClient();
  const mutationKey = learningSectionDeepDiveKey(programId, lessonId, sectionIndex);
  const { mutate } = useMutation({
    mutationKey,
    mutationFn: async (focus: string | null): Promise<DeepenLearningSectionResultDto> => {
      const result = await api.deepenLearningSection({ programId, lessonId, sectionIndex, focus });
      if (!result.ok) throw failureToError(result);
      return result.data;
    },
    onSuccess: () => invalidateLearningSourcesAdded(client, programId),
  });
  const latest = useMutationState({ filters: { mutationKey }, select: (mutation) => mutation.state }).at(-1);
  const isPending = latest?.status === 'pending';
  const error = latest?.error ?? null;
  const deepen = useCallback((focus: string | null, onSaved: () => void) => {
    if (!isPending) mutate(focus, { onSuccess: onSaved });
  }, [isPending, mutate]);
  return { deepen, isPending, error };
}
