import { heldLessonIds } from '@/features/learning/lessons/review/claimReviewPresentation';
import type {
  LearningGenerationActivity,
  LearningGenerationJob,
  LearningGenerationJobKind,
  LearningGenerationPhase,
  LearningStatementPlan,
} from '@/lib/bindings';

export type PreparationPhase = { title: string; detail: string; next: string; group: number };

export const PREPARATION_PHASES: Record<LearningGenerationPhase, PreparationPhase> = {
  references: { title: 'Preparing reference material', detail: 'Loading saved sources for this lesson.', next: 'Write the lesson draft.', group: 0 },
  writing: { title: 'Building the lesson draft', detail: 'Writing explanations, examples, and practice activities.', next: 'Review explanations and answers.', group: 1 },
  review: { title: 'Reviewing teaching and assessments', detail: 'Checking explanations, citations, and answer keys.', next: 'Check factual statements.', group: 2 },
  inventory: { title: 'Identifying factual statements', detail: 'Listing claims to check against your sources.', next: 'Check section coverage.', group: 3 },
  coverage: { title: 'Checking every section is covered', detail: 'Confirming all sections and key points are checked.', next: 'Run examples and verify claims.', group: 3 },
  examples: { title: 'Checking worked examples', detail: 'Running code examples where supported.', next: 'Verify claims against references.', group: 3 },
  evidence: { title: 'Verifying factual statements', detail: 'Checking each claim against saved sources.', next: 'Resolve any gaps before publishing.', group: 4 },
  research: { title: 'Researching unresolved statements', detail: 'Finding authoritative references for remaining gaps.', next: 'Review new sources and revise if needed.', group: 4 },
  repair: { title: 'Repairing the draft', detail: 'Revising sections using the review findings.', next: 'Re-verify the updated lesson.', group: 4 },
  questions: { title: 'Writing quiz questions', detail: 'Creating and checking practice questions.', next: 'Save the lesson and quiz.', group: 5 },
  publishing: { title: 'Saving the verified lesson', detail: 'Finalizing the lesson for study.', next: 'Opens for study.', group: 5 },
};

/**
 * The step a job shows: its phase, or, while a repaired draft goes back
 * through an earlier check, that check at the furthest step reached.
 */
export function shownPhase(activity: LearningGenerationActivity): PreparationPhase {
  const current = PREPARATION_PHASES[activity.phase];
  const furthest = PREPARATION_PHASES[activity.reached ?? activity.phase].group;
  if (furthest <= current.group) return current;
  return {
    title: 'Checking the repaired draft again',
    detail: `${current.title}, now on the repaired draft. Unchanged checks can be reused.`,
    next: current.next,
    group: furthest,
  };
}

export const WAITING_FOR_THE_MODEL = 'Waiting for the model';

/** The stage a preparing lesson shows: that it waits for the model, while its model requests wait for a slot and none holds one. */
export function stageText(activity: LearningGenerationActivity | null | undefined, stage: string): string {
  return activity?.waitingForModel ? WAITING_FOR_THE_MODEL : stage;
}

/** "73 statements: 36 to check against their sources, 29 to check for consistency, 8 common knowledge". */
export function statementsLine(plan: LearningStatementPlan): string {
  const total = plan.sourced + plan.reasoning + plan.common;
  return `${total} ${total === 1 ? 'statement' : 'statements'}: ${plan.sourced} to check against their sources, ${plan.reasoning} to check for consistency, ${plan.common} common knowledge`;
}

/**
 * "112 calls so far, at most 278". The most is known once the statements are
 * sorted, and only comes down; before that the calls so far stand alone, and
 * before the first call there is nothing to say.
 */
export function callsLine(activity: LearningGenerationActivity): string | null {
  const calls = activity.modelCalls ?? 0;
  const most = activity.modelCallsCeiling ?? null;
  if (calls === 0 && most == null) return null;
  const made = `${calls} ${calls === 1 ? 'call' : 'calls'} so far`;
  return most == null ? made : `${made}, at most ${most}`;
}

/**
 * "Preparing · 40 of 44 checked" while the claims are checked, and
 * "Preparing · Repairing the draft" in any other phase: every claim can have
 * had its check while the job goes on repairing and reviewing the lesson.
 */
export function preparingLine(activity: LearningGenerationActivity | null | undefined): string {
  if (!activity) return 'Preparing';
  const stage = activity.phase === 'evidence' && activity.checksTotal > 0
    ? `${activity.checksCompleted} of ${activity.checksTotal} checked`
    : shownPhase(activity).title;
  return `Preparing · ${stageText(activity, stage)}`;
}

export function preparationDuration(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds));
  if (total >= 3600) return `${Math.floor(total / 3600)}h ${Math.floor(total % 3600 / 60)}m`;
  if (total >= 60) return `${Math.floor(total / 60)}m ${total % 60}s`;
  return `${total}s`;
}

export function jobKindLabel(kind: LearningGenerationJobKind): string {
  switch (kind) {
    case 'lesson_preparation':
      return 'Lesson preparation';
    case 'program_outline':
      return 'Program outline';
    case 'assessment_variant':
      return 'Assessment variant';
    case 'adaptive_follow_up':
      return 'Adaptive follow-up';
    case 'practical_activity':
      return 'Practical activity';
    case 'quiz_bank':
      return 'Quiz questions';
    case 'quiz_grading':
      return 'Grading quiz';
    case 'course_plan':
      return 'Planning topics';
  }
}

export function isJobReconnecting(
  job: Pick<LearningGenerationJob, 'status' | 'error'> | null | undefined,
): boolean {
  return job?.status === 'pending' && Boolean(job.error);
}

/** What a lesson preparation job is doing, as both the full panel and the compact line show it. */
export type PreparationState = {
  /** Running, waiting for a slot, or about to start. */
  active: boolean;
  /** Paused by the user; resumes only on Resume. */
  paused: boolean;
  queued: boolean;
  /** Waiting for the model or network, and retrying by itself. */
  reconnecting: boolean;
  phase?: PreparationPhase;
  /** Lessons held for the user's review: not a failure. */
  held: string[];
};

export function preparationState(job: LearningGenerationJob | undefined, pending: boolean): PreparationState {
  const queued = job?.status === 'pending';
  return {
    active: job ? ['pending', 'running'].includes(job.status) : pending,
    paused: job?.status === 'cancelled',
    queued,
    reconnecting: isJobReconnecting(job),
    phase: job?.activity ? shownPhase(job.activity) : undefined,
    held: heldLessonIds(job),
  };
}

/**
 * One line for the job, for tabs other than Lessons: "Preparing lesson:
 * <title> · <current step>", "Lesson preparation failed: <title>". Null when
 * there is nothing to show: no job, nothing pending and no error.
 */
export function preparationSummary(job: LearningGenerationJob | undefined, state: PreparationState, error?: string, queuedMore = 0): string | null {
  const title = job?.activity?.lessonTitle;
  const named = (label: string) => (title ? `${label}: ${title}` : label);
  if (state.held.length > 0) return named('Lesson waiting for your review');
  if (state.reconnecting) return named('Lesson preparation will resume automatically');
  if (state.active) return `${named('Preparing lesson')} · ${stageText(job?.activity, state.queued ? 'Queued' : state.phase?.title ?? 'Starting')}${queuedMore > 0 ? ` · ${queuedMore} more queued` : ''}`;
  if (state.paused) return named('Lesson preparation paused');
  if (job && job.status !== 'completed') return named(`Lesson preparation ${job.status}`);
  if (error) return 'Lesson preparation failed';
  return null;
}
