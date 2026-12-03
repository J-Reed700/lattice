import { Square } from 'lucide-react';

import { Button } from '@/components/ui/button';
import type { OtherCourseJobRow } from '@/features/learning/lessons/preparationControlModel';
import type { LearningGenerationJob } from '@/lib/bindings';

export function OtherCourseJobsList({
  jobs,
  isMutating,
  onStopJob,
}: {
  jobs: OtherCourseJobRow[];
  isMutating: boolean;
  onStopJob: (job: LearningGenerationJob, label: string) => void;
}) {
  if (jobs.length === 0) return null;

  return (
    <section
      aria-label="Other active course jobs"
      className="mb-4 rounded-xl border border-border-default bg-surface p-3.5"
    >
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-semibold uppercase tracking-[.08em] text-text-secondary">
          Other active course jobs ({jobs.length})
        </h3>
      </div>
      <ul className="mt-2.5 divide-y divide-border-subtle">
        {jobs.map((item) => (
          <li key={item.job.id} className="flex flex-wrap items-center justify-between gap-3 py-2 first:pt-0 last:pb-0">
            <div className="min-w-0 flex-1">
              <div className="flex flex-wrap items-center gap-2">
                <span className="truncate text-xs font-medium text-text-primary">{item.label}</span>
                <span className="rounded-full border border-border-subtle bg-bg px-2 py-0.5 text-[10px] font-medium capitalize text-text-secondary">
                  {item.job.status === 'running' ? 'Running' : 'Queued'}
                </span>
              </div>
              <p className="mt-0.5 truncate text-xs text-text-muted">{item.detail}</p>
            </div>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={isMutating}
              aria-label={`Stop ${item.label}`}
              onClick={() => onStopJob(item.job, item.label)}
            >
              <Square size={12} aria-hidden="true" />
              Stop
            </Button>
          </li>
        ))}
      </ul>
    </section>
  );
}
