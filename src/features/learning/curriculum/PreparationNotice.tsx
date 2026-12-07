import { useState } from 'react';

import { LessonPreparationLine } from '@/features/learning/lessons/LessonPreparationLine';
import { LessonPreparationStatus } from '@/features/learning/lessons/LessonPreparationProgress';
import type { usePreparationBannerState } from '@/features/learning/lessons/usePreparationBannerState';
import type { LearningProgramDto } from '@/lib/bindings';

/**
 * How the course's lesson preparation shows over the workspace tabs: the full
 * panel on Lessons, one line elsewhere, and nothing while it is minimized.
 */
export function PreparationNotice({ program, onLessons, banner, preparePending, error, planFailed, lessonTitles, onReview, onManageQueue, onViewLessons, onRetryPlan }: {
  program: LearningProgramDto;
  /** The workspace is on its Lessons tab. */
  onLessons: boolean;
  banner: ReturnType<typeof usePreparationBannerState>;
  preparePending: boolean;
  error?: Error;
  /** The plan the progress is read from could not be loaded. */
  planFailed: boolean;
  lessonTitles: Record<string, string>;
  onReview?: (programId: string, lessonId: string, claimId?: string) => void;
  onManageQueue: () => void;
  onViewLessons: () => void;
  onRetryPlan: () => void;
}) {
  // Held here, which stays mounted across the tabs, so an opened Details survives a tab switch.
  const [expanded, setExpanded] = useState(false);
  if (program.summary.status !== 'active') return null;
  const { preparationJob, queuedMore, failedPreparationJobs, preparationMinimized, setPreparationMinimized, dismissedJobIds, dismissPreparationJobs } = banner;
  return (
    <>
      {!preparationMinimized && (onLessons
        ? <LessonPreparationStatus job={preparationJob} queuedMore={queuedMore} failedJobs={failedPreparationJobs} pending={preparePending} programId={program.summary.id} revision={program.summary.revision} error={error?.message} expanded={expanded} onExpandedChange={setExpanded} lessonTitles={lessonTitles} onReview={onReview} onManageQueue={onManageQueue} dismissedJobIds={dismissedJobIds} onDismissJobs={dismissPreparationJobs} onMinimize={() => setPreparationMinimized(true)} />
        : <LessonPreparationLine job={preparationJob} queuedMore={queuedMore} failedCount={failedPreparationJobs.length} pending={preparePending} programId={program.summary.id} error={error?.message} onView={onViewLessons} onManageQueue={onManageQueue} onMinimize={() => setPreparationMinimized(true)} />)}
      {planFailed && preparePending && <p role="alert" className="my-3 text-sm text-danger-fg">Progress could not be loaded. <button type="button" className="underline" onClick={onRetryPlan}>Retry progress</button></p>}
    </>
  );
}
