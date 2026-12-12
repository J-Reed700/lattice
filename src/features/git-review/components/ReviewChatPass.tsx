import { toast } from '@/stores/toastStore';

import { useCancelAiPass, usePassJobs } from '../api/pass';
import { describePass, livePass } from '../model/pass';

/**
 * One line above the composer while a background review of this review is
 * queued or reading: how far it has got, and a way to stop it. The toast that
 * announces the pass goes after a few seconds; this stays until the pass ends.
 * Its drafts are drawn in the columns as they are written.
 */
export function ReviewChatPass({ reviewId }: { reviewId: string }) {
  const jobs = usePassJobs();
  const { mutate: cancel, isPending } = useCancelAiPass();
  const job = livePass(jobs.data, reviewId);
  if (!job) return null;

  return (
    <p
      role="status"
      className="flex items-center gap-2 border-t border-border-subtle px-6 py-1.5 text-xs tabular-nums text-text-muted"
    >
      <span className="min-w-0 truncate text-text-secondary">{describePass(job)}</span>
      <span aria-hidden="true">·</span>
      <button
        type="button"
        disabled={isPending}
        onClick={() =>
          cancel(job.id, { onError: (error) => toast.error("Couldn't cancel the review", { message: error.message }) })
        }
        className="rounded-sm text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
      >
        Cancel
      </button>
    </p>
  );
}
