import { ChevronUp, CirclePause, LoaderCircle } from 'lucide-react';

import { preparationState, preparationSummary } from '@/features/learning/lessons/lessonPreparationActivity';
import { useReloadWhenPrepared } from '@/features/learning/lessons/LessonPreparationProgress';
import type { LearningGenerationJob } from '@/lib/bindings';

/**
 * The lesson preparation job in one line, for tabs other than Lessons, where
 * the full progress panel would push the tab's own content off screen.
 */
export function LessonPreparationLine({ job, queuedMore = 0, failedCount = 0, pending, programId, error, onView, onManageQueue, onMinimize }: {
  job?: LearningGenerationJob; queuedMore?: number; failedCount?: number; pending: boolean; programId: string; error?: string; onView: () => void; onManageQueue?: () => void; onMinimize?: () => void;
}) {
  useReloadWhenPrepared(job, programId);
  const state = preparationState(job, pending);
  const summary = preparationSummary(job, state, error, queuedMore);
  const failedNote = failedCount > 0 ? `${failedCount} failed` : null;
  const line = summary && failedNote ? `${summary} · ${failedNote}` : summary ?? (failedCount > 0 ? `Lesson preparation failed (${failedCount})` : null);
  if (!line) return null;
  const working = state.active && !state.reconnecting;
  const canManageQueue = Boolean(
    onManageQueue && (queuedMore > 0 || state.active || state.paused || failedCount > 0 || (job && job.status !== 'completed')),
  );
  return <section aria-label="Lesson preparation" className="my-2 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-accent/30 bg-accent/5 px-3.5 py-2">
    <p role="status" className="flex min-w-0 items-center gap-2 text-xs font-medium text-text-primary">
      {working ? <LoaderCircle size={14} className="shrink-0 animate-spin text-accent motion-reduce:animate-none" aria-hidden="true" /> : <CirclePause size={14} className="shrink-0 text-accent" aria-hidden="true" />}
      <span className="min-w-0 wrap-break-word">{line}</span>
    </p>
    <div className="flex items-center gap-1.5">
      {canManageQueue && (
        <button type="button" onClick={onManageQueue} className="h-7 rounded-lg border border-border-default bg-surface px-2.5 text-xs font-medium text-text-primary transition-colors hover:bg-surface-raised">
          Manage queue
        </button>
      )}
      <button type="button" onClick={onView} className="h-7 rounded-lg border border-border-default bg-surface px-2.5 text-xs font-medium text-text-primary transition-colors hover:bg-surface-raised">View</button>
      {onMinimize && (
        <button
          type="button"
          onClick={onMinimize}
          aria-label="Minimize lesson preparation"
          title="Minimize preparation banner"
          className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-text-muted transition-colors hover:bg-surface-raised hover:text-text-primary"
        >
          <ChevronUp size={14} aria-hidden="true" />
        </button>
      )}
    </div>
  </section>;
}
