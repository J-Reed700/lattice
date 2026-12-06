import {
  LEARNING_MEMORY_ROOT,
  LEARNING_PRACTICE_DUE_ROOT,
  LEARNING_PROGRAMS_KEY,
  LEARNING_RECALL_ROOT,
  STUDY_DECK_ROOT,
  learningClaimReviewPrefix,
  learningCoursePlanKey,
  learningLessonEvidencePrefix,
  learningOutlineEvidencePrefix,
  learningPlanKey,
  learningProgramKey,
  learningQuizOverviewKey,
} from '@/features/learning/api/learningQueryKeys';
import type { EditActionName } from '@/lib/bindings';
import { registerAffected } from '@/shared/edits/affected';
import { registerActionLabel } from '@/shared/edits/origins';

import type { QueryClient } from '@tanstack/react-query';

const LEARNING_ACTION_LABELS: Record<EditActionName, string> = {
  'claim.edit': 'Edited in the claim review',
  'claim.remove': 'Removed in the claim review',
  'claim.put_back': 'Put back in the claim review',
  'claim.restore': 'Original restored in the claim review',
  'claim.remove_sentence': 'Sentence removed from a teaching note',
};

let registered = false;

/** What reads a course's recall cards besides its Recall workspace: the notebooks and what practice is due. */
export async function refreshRecallReaders(client: QueryClient): Promise<void> {
  await Promise.all([
    client.invalidateQueries({ queryKey: LEARNING_MEMORY_ROOT }),
    client.invalidateQueries({ queryKey: LEARNING_PRACTICE_DUE_ROOT }),
  ]);
}

/** Register Learning's query-invalidation groups and action-origin labels once. */
export function registerLearningAffected(): void {
  if (registered) return;
  registered = true;

  registerAffected('learning.program', async ({ container }, client) => {
    await client.invalidateQueries({ queryKey: learningProgramKey(container) });
  });

  registerAffected('learning.plan', async ({ container }, client) => {
    await Promise.all([
      client.invalidateQueries({ queryKey: learningPlanKey(container) }),
      client.invalidateQueries({ queryKey: learningCoursePlanKey(container) }),
      client.invalidateQueries({ queryKey: learningOutlineEvidencePrefix(container) }),
      client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY }),
    ]);
  });

  registerAffected('learning.claims', async ({ container }, client) => {
    await Promise.all([
      client.invalidateQueries({ queryKey: learningClaimReviewPrefix(container) }),
      client.invalidateQueries({ queryKey: learningLessonEvidencePrefix(container) }),
    ]);
  });

  registerAffected('learning.quizzes', async ({ container }, client) => {
    await client.invalidateQueries({ queryKey: learningQuizOverviewKey(container) });
  });

  registerAffected('learning.recall', async (_scope, client) => {
    await Promise.all([
      client.invalidateQueries({ queryKey: LEARNING_RECALL_ROOT }),
      refreshRecallReaders(client),
    ]);
  });

  registerAffected('study.decks', async (_scope, client) => {
    await client.invalidateQueries({ queryKey: STUDY_DECK_ROOT });
  });

  for (const [name, label] of Object.entries(LEARNING_ACTION_LABELS)) {
    registerActionLabel(name, label);
  }
}
