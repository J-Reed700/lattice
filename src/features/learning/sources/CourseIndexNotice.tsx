import { useState } from 'react';

import { X } from 'lucide-react';
import { Link } from 'react-router';

import type { CourseIndexStatusDto } from '@/lib/bindings';

import { describeIndexCounts, describeTimeLeft, indexPercent, type IndexingStatus } from './courseIndexProgress';
import { useCourseIndexStatus, useCourseIndexStatusEvents } from './useCourseIndexStatus';

/** Where the embedding model is chosen. */
export const EMBEDDING_SETTINGS = '/settings?tab=downloaded-models';

/** The notice's first line for a status; `null` when the course is ready. Exported for tests. */
export function describeCourseIndex(status: CourseIndexStatusDto | null): string | null {
  switch (status?.state) {
    case 'indexing':
      return status.waitingTurn ? 'Waiting to index this course’s references' : 'Indexing this course’s references';
    case 'noEmbeddingModel':
      return 'References are searched by words only. Choose an embedding model in Settings to search by meaning';
    case 'unavailable':
      return `References are searched by words only. ${status.reason}`;
    default:
      return null;
  }
}

/** What indexing means for the course meanwhile, after its counts. Exported for tests. */
export function describeIndexingMeanwhile(status: IndexingStatus): string {
  const meanwhile = 'Search covers the whole course by its words and sharpens as passages embed; lesson preparation and verification wait until it finishes.';
  return status.waitingTurn ? `Another course’s references are indexing first, and this course starts when they finish. ${meanwhile}` : meanwhile;
}

/** How far the course's passages are embedded: filled while counted, pulsing before. */
function IndexBar({ status }: { status: IndexingStatus }) {
  if (status.total <= 0) {
    if (status.waitingTurn) return null;
    return <div aria-hidden="true" className="mt-2.5 h-1.5 animate-pulse rounded-full bg-accent/30 motion-reduce:animate-none" />;
  }
  const percent = indexPercent(status.embedded, status.total);
  return (
    <div role="progressbar" aria-label="Passages embedded" aria-valuemin={0} aria-valuemax={status.total} aria-valuenow={Math.min(status.embedded, status.total)} aria-valuetext={describeIndexCounts(status) ?? undefined}
      className="mt-2.5 h-1.5 overflow-hidden rounded-full bg-border">
      <div className="h-full rounded-full bg-accent transition-[width] duration-300 motion-reduce:transition-none" style={{ width: `${percent}%` }} />
    </div>
  );
}

/**
 * The course's index while its references are not searched by meaning, at
 * the top of the course workspace: while they index, a bar of the passages
 * embedded, their counts and the time left at the build's measured pace
 * (search reads their words at once; lesson preparation waits, and says so
 * beside each held action); without an embedding model; or when the index
 * cannot be read. A ready course shows nothing. Each embedded batch moves
 * the build's job, which reads the status again.
 */
export function CourseIndexNotice({ programId }: { programId: string }) {
  useCourseIndexStatusEvents(programId);
  const status = useCourseIndexStatus(programId);
  const [dismissedForProgram, setDismissedForProgram] = useState<string | null>(null);
  const words = describeCourseIndex(status);
  if (!status || !words) return null;
  if (status.state !== 'indexing') {
    if (status.state === 'noEmbeddingModel' && dismissedForProgram === programId) return null;
    return (
      <div role="status" className="mt-2 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-border-subtle bg-surface-sunken/70 px-3 py-1.5 text-xs leading-5 text-text-secondary">
        <p className="min-w-0 flex-1">
          {words}
          {status.state === 'noEmbeddingModel' && <> · <Link to={EMBEDDING_SETTINGS} className="font-medium text-accent underline underline-offset-2">Open model settings</Link></>}
        </p>
        {status.state === 'noEmbeddingModel' && (
          <button
            type="button"
            aria-label="Dismiss search notice"
            title="Dismiss"
            onClick={() => setDismissedForProgram(programId)}
            className="inline-flex h-5 w-5 shrink-0 items-center justify-center rounded text-text-muted transition-colors hover:bg-surface hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X size={13} aria-hidden="true" />
          </button>
        )}
      </div>
    );
  }
  const counts = describeIndexCounts(status);
  const left = describeTimeLeft(status);
  return (
    <section role="status" aria-label="Course index" className="mt-2.5 rounded-xl border border-accent/25 bg-accent/5 px-3.5 py-2.5">
      <div className="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1">
        <p className="flex min-w-0 items-center gap-2 text-xs font-medium text-text-primary">
          {!status.waitingTurn && <span aria-hidden="true" className="h-1.5 w-1.5 shrink-0 animate-pulse rounded-full bg-accent motion-reduce:animate-none" />}
          {words}
        </p>
        {/* The counts move with every batch; only a change of state is announced. */}
        {left && <p aria-live="off" className="text-xs tabular-nums text-text-secondary">{left}</p>}
      </div>
      <IndexBar status={status} />
      <p className="mt-1.5 text-xs leading-5 text-text-secondary">
        {counts && <><span aria-live="off" className="font-medium tabular-nums text-text-primary">{counts}</span> · </>}
        {describeIndexingMeanwhile(status)}
      </p>
    </section>
  );
}
