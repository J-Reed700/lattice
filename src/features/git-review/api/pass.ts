import { useMutation } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { jobKeys, useJobs } from '@/features/jobs/api';
import type * as Wire from '@/lib/bindings';
import { unwrapApiResult, type ApiError } from '@/types/api/result';

/** The jobs runtime's name for the background pass: what its `jobs://status` events carry as `kind`. */
export const PASS_JOB_KIND = 'git_review.pass';

const PASS_JOBS = [PASS_JOB_KIND] as const;

/** Where the jobs list of the passes is cached. */
export const passJobsKey = jobKeys.list(PASS_JOBS);

/**
 * The passes that were queued or reading when the page opened, and every
 * status the jobs runtime has published for one since, ended ones included: the
 * one record of whether a pass is reading, how far it has got and how it ended.
 */
export function usePassJobs() {
  return useJobs(PASS_JOBS);
}

/**
 * Review with AI on a change too large for one turn (design §10.9, §12.7): the
 * backend answers whether the change fits one turn, and for a larger one
 * queues the pass. Its drafts arrive through the discussions' own event, and
 * its progress through the jobs' (`useJobStatus`), so nothing here reads them.
 */

type Failure = ApiError;

const LOCAL = { retry: false } as const;

/** Asks for a review with AI; a change too large for one turn starts a background pass. */
export function useStartAiPass() {
  const api = useApi();
  return useMutation<Wire.AiPassDto, Failure, { reviewId: string; filter: Wire.FilterDto; conversationId: string; verify?: boolean }>({
    mutationFn: async ({ reviewId, filter, conversationId, verify }) =>
      unwrapApiResult(await api.gitReviewStartAiPass(reviewId, filter, conversationId, verify)),
    ...LOCAL,
  });
}

/** Cancels a background review by its job. */
export function useCancelAiPass() {
  const api = useApi();
  return useMutation<void, Failure, string>({
    mutationFn: async (jobId) => {
      unwrapApiResult(await api.gitReviewCancelAiPass(jobId));
    },
    ...LOCAL,
  });
}
