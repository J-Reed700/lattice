import type { PreparationStatusCounts } from '@/features/learning/lessons/preparationControlModel';
import { currentPreparationJobs, heldLessonIds } from '@/features/learning/lessons/review/claimReviewPresentation';
import type { LearningGenerationJob } from '@/lib/bindings';

/** "Queued · 2 ahead", or "Queued" when nothing is ahead. */
export function queuedLine(ahead: number): string {
  return ahead > 0 ? `Queued · ${ahead} ahead` : 'Queued';
}

/** "4 of 18 lessons ready · 2 preparing · 11 waiting · 1 needs attention", the parts that are zero left out; null when nothing is in flight. */
export function coursePreparationLine(counts: PreparationStatusCounts): string | null {
  const { ready, total, running: preparing, queued: waiting, paused, failed, needs_review: needsReview } = counts;
  const attention = failed + needsReview;
  if (preparing + waiting + paused + attention === 0) return null;
  return [
    `${ready} of ${total} lessons ready`,
    preparing > 0 ? `${preparing} preparing` : null,
    waiting > 0 ? `${waiting} waiting` : null,
    paused > 0 ? `${paused} paused` : null,
    attention > 0 ? `${attention} ${attention === 1 ? 'needs' : 'need'} attention` : null,
  ].filter(Boolean).join(' · ');
}

/** Whole minutes between lessons, the median gap between finishes where the next lesson was already queued; null when no gap counts. */
export function preparationPaceMinutes(jobs: LearningGenerationJob[]): number | null {
  const finished = currentPreparationJobs(jobs)
    .filter((job) => job.status === 'completed' && !job.endedBy && heldLessonIds(job).length === 0)
    .flatMap((job) => (job.finishedAt == null ? [] : [{ createdAt: job.createdAt, finishedAt: job.finishedAt }]))
    .sort((a, b) => a.finishedAt - b.finishedAt);
  const gaps = finished.slice(1)
    .flatMap((next, index) => {
      const previous = finished[index];
      return previous && next.createdAt <= previous.finishedAt ? [next.finishedAt - previous.finishedAt] : [];
    })
    .sort((a, b) => a - b);
  if (gaps.length === 0) return null;
  const middle = Math.floor(gaps.length / 2);
  const median = gaps.length % 2 ? gaps[middle] ?? 0 : ((gaps[middle - 1] ?? 0) + (gaps[middle] ?? 0)) / 2;
  return Math.max(1, Math.round(median / 60_000));
}

export const paceLine = (minutes: number) => `About one lesson every ${minutes} min so far`;
