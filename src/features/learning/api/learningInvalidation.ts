import {
  LEARNING_ALL_TANGENTS_KEY,
  LEARNING_PRACTICE_SESSION_ROOT,
  LEARNING_PROGRAMS_KEY,
  LEARNING_QUIZ_FORM_ROOT,
  STUDY_DECK_ROOT,
  learningCanvasKey,
  learningClaimReviewPrefix,
  learningCourseIndexStatusKey,
  learningCoursePlanKey,
  learningCourseTangentsKey,
  learningExerciseSessionsKey,
  learningLessonAuditPrefix,
  learningLessonEvidencePrefix,
  learningMemoryKey,
  learningOutlineEvidencePrefix,
  learningPlanKey,
  learningPracticalWorkspaceKey,
  learningPracticeDueKey,
  learningPracticeFitKey,
  learningPracticeProfileKey,
  learningPracticeWorkspaceKey,
  learningProgramKey,
  learningQuizOverviewKey,
  learningRecallKey,
  learningSemanticSourcesPrefix,
  learningSourceSearchPrefix,
  learningSourceTrustPrefix,
  learningSourceVersionPrefix,
  learningSourcesKey,
  learningVerifierAuditKey,
  tutorChatsKey,
} from '@/features/learning/api/learningQueryKeys';
import { refreshRecallReaders, registerLearningAffected } from '@/features/learning/edits/affected';
import type { CourseTurnEffect } from '@/lib/bindings';
import { refreshAffected } from '@/shared/edits/affected';

import type { QueryClient, QueryKey } from '@tanstack/react-query';

/** Source revisions are independent of curriculum revisions. Refresh every
 * source-derived view, including inactive queries reopened during staleTime. */
export async function invalidateLearningSourceDependents(client: QueryClient, programId: string) {
  await Promise.all([
    LEARNING_PROGRAMS_KEY,
    learningProgramKey(programId),
    learningPlanKey(programId),
    learningLessonEvidencePrefix(programId),
    learningOutlineEvidencePrefix(programId),
    // Deleting a source reopens the claims it resolved (§5.3).
    learningClaimReviewPrefix(programId),
    learningSourceVersionPrefix(programId),
    learningSourceSearchPrefix(programId),
    learningSemanticSourcesPrefix(programId),
    learningSourceTrustPrefix(programId),
    learningCourseIndexStatusKey(programId),
  ].map((queryKey) => client.invalidateQueries({ queryKey })));
}

/** A step that can add sources to a course (a web search, an import) cannot say
 * whether it did, so refresh the program, every source-derived view and the
 * source library itself. */
export async function invalidateLearningSourcesAdded(client: QueryClient, programId: string) {
  await Promise.all([
    invalidateLearningSourceDependents(client, programId),
    client.invalidateQueries({ queryKey: learningSourcesKey(programId) }),
  ]);
}

/** Recall cards are study cards: their refreshes are the study feature's, in no one container. */
const STUDY_SCOPE = { feature: 'study', container: '' } as const;

/** A recall card was reviewed, added or changed. Its deck, the Recall view and
 * notebook of its course, and what practice is due all read it, and a card does
 * not say which course it is in, so every course's views are read again. */
export function invalidateRecallChanged(client: QueryClient): Promise<void> {
  registerLearningAffected();
  return refreshAffected(['study.decks', 'learning.recall'], STUDY_SCOPE, client);
}

/** A course's recall card changed, and the course's Recall workspace the change
 * answered with is already in the cache: the decks and every other view that
 * reads the card are read again, and that workspace is not read twice. */
export async function invalidateRecallReaders(client: QueryClient): Promise<void> {
  registerLearningAffected();
  await Promise.all([
    refreshAffected(['study.decks'], STUDY_SCOPE, client),
    refreshRecallReaders(client),
  ]);
}

/** A tangent of a course was made, removed or written in: its course's list and the list of every course's tangents. */
export async function invalidateLearningTangents(client: QueryClient, programId: string) {
  await Promise.all([
    client.invalidateQueries({ queryKey: learningCourseTangentsKey(programId) }),
    client.invalidateQueries({ queryKey: LEARNING_ALL_TANGENTS_KEY }),
  ]);
}

/** A practice session of the course started or finished: the course's sessions and what is due to practise. */
export async function invalidatePracticeSessions(client: QueryClient, programId: string) {
  await Promise.all([
    client.invalidateQueries({ queryKey: learningExerciseSessionsKey(programId) }),
    client.invalidateQueries({ queryKey: learningPracticeDueKey(programId) }),
  ]);
}

/** The query keys of the views one effect of a course turn changes, in one course. */
const COURSE_TURN_VIEWS: Record<CourseTurnEffect, (programId: string) => readonly QueryKey[]> = {
  notebook: (programId) => [learningMemoryKey(programId)],
  recall_cards: (programId) => [learningRecallKey(programId), STUDY_DECK_ROOT],
  practice_due: (programId) => [learningPracticeDueKey(programId)],
};

/** Reads again every view a course turn's tools can change, which the backend
 * lists as `COURSE_TURN_EFFECTS`. */
export async function invalidateCourseTurnEffects(client: QueryClient, programId: string) {
  const { COURSE_TURN_EFFECTS } = await import('@/lib/bindings');
  await Promise.all(
    COURSE_TURN_EFFECTS
      .flatMap((effect) => COURSE_TURN_VIEWS[effect](programId))
      .map((queryKey) => client.invalidateQueries({ queryKey })),
  );
}

/** Imports replace complete aggregates, not just source material. Clear detail
 * snapshots too: the same session/form ID can now contain different data or no
 * longer exist. Cancel old reads before refreshing so they cannot win the race. */
export async function refreshLearningProgramAfterImport(client: QueryClient, programId: string) {
  const workspaces = [
    learningMemoryKey(programId),
    learningCanvasKey(programId),
    learningRecallKey(programId),
    learningCoursePlanKey(programId),
    learningPracticeWorkspaceKey(programId),
    learningPracticalWorkspaceKey(programId),
    learningPracticeProfileKey(programId),
    learningPracticeFitKey(programId),
    learningPracticeDueKey(programId),
    learningExerciseSessionsKey(programId),
    learningQuizOverviewKey(programId),
    learningVerifierAuditKey(programId),
    learningLessonAuditPrefix(programId),
  ];
  const details = {
    predicate: (query: { queryKey: readonly unknown[]; state: { data: unknown } }) => {
      if (![LEARNING_PRACTICE_SESSION_ROOT, LEARNING_QUIZ_FORM_ROOT].some(([root]) => root === query.queryKey[0])) return false;
      // A pending first read has no owner yet; cancel it conservatively as well.
      const data = query.state.data as { programId?: string } | undefined;
      return !data || data.programId === programId;
    },
  };
  await Promise.all([
    ...workspaces.map((queryKey) => client.cancelQueries({ queryKey })),
    client.cancelQueries(details),
  ]);
  await Promise.all([
    invalidateLearningSourcesAdded(client, programId),
    ...workspaces.map((queryKey) => client.resetQueries({ queryKey })),
    client.resetQueries(details),
    // A replaced program can also replace its linked study deck and its
    // tangents, and binds its tutor chats again to the lessons it brought.
    client.invalidateQueries({ queryKey: STUDY_DECK_ROOT }),
    invalidateLearningTangents(client, programId),
    client.invalidateQueries({ queryKey: tutorChatsKey(programId) }),
  ]);
}
