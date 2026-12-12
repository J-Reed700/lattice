import type * as Wire from '@/lib/bindings';

/**
 * The background review (design §10.9) as the page shows it while it runs: the
 * job the jobs runtime holds for a review, which is the one source for whether
 * a pass is reading and how far it has got.
 */

/** The pass queued or reading `reviewId`; a review has at most one at a time. */
export function livePass(jobs: readonly Wire.JobDto[] | undefined, reviewId: string): Wire.JobDto | undefined {
  return jobs?.find((job) => job.subjectId === reviewId && (job.status === 'pending' || job.status === 'running'));
}

/** What the line above the composer says of a pass that has not ended: "Review with AI · Read 3 of 12 files". */
export function describePass(job: Pick<Wire.JobDto, 'status' | 'progressMessage'>): string {
  return job.status === 'pending' ? 'Review with AI is waiting for its turn' : `Review with AI · ${job.progressMessage}`;
}
