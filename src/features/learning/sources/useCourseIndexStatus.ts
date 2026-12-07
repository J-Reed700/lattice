import { useCallback, useEffect, useRef } from 'react';

import { queryOptions, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { useJobStatus, type JobDto } from '@/features/jobs/api';
import { learningCourseIndexStatusKey } from '@/features/learning/api/learningQueryKeys';
import { downloadedModelsQueryOptions } from '@/features/model/hooks/useDownloadedModels';
import VaultAPI, { type ApiClient } from '@/lib/api';
import type { CourseIndexStatusDto } from '@/lib/bindings';
import { unwrapApiResult } from '@/types/api/result';

import { describeIndexWait } from './courseIndexProgress';

/** The job kind of a course index build; its subject is the course. */
export const COURSE_INDEX_JOB = 'learning.course_index';

const statusQuery = (programId: string, api: ApiClient = VaultAPI) =>
  queryOptions<CourseIndexStatusDto>({
    queryKey: learningCourseIndexStatusKey(programId),
    queryFn: async () => unwrapApiResult(await api.courseIndexStatus(programId)),
  });

/** The course's index status as last read; `null` until it has been. */
export function useCourseIndexStatus(programId: string | null | undefined): CourseIndexStatusDto | null {
  const api = useApi();
  const { data } = useQuery({
    ...statusQuery(programId ?? '', api),
    enabled: Boolean(programId),
    staleTime: (query) => (query.state.data?.state === 'noEmbeddingModel' ? 0 : 5 * 60 * 1000),
    refetchOnMount: (query) => (query.state.data?.state === 'noEmbeddingModel' ? 'always' : true),
  });
  return programId ? data ?? null : null;
}

/**
 * Reads the course's status again whenever one of its index builds moves
 * (queued, each progress write, finished), and when an embedding model
 * becomes active while the course has none. Mount once per open course (the
 * notice does), so each change reads the status once however many views show
 * it; a status needs no timer, since a build that has not started is still indexing.
 */
export function useCourseIndexStatusEvents(programId: string | null | undefined): void {
  const api = useApi();
  const client = useQueryClient();
  const refresh = useCallback(
    (job: JobDto) => {
      if (job.kind === COURSE_INDEX_JOB && programId && job.subjectId === programId) {
        void client.invalidateQueries({ queryKey: learningCourseIndexStatusKey(programId), exact: true });
      }
    },
    [client, programId]
  );
  useJobStatus(refresh);

  const models = useQuery(downloadedModelsQueryOptions(api));
  const activeEmbeddingId = models.isFetched
    ? ((models.data ?? []).find((model) => model.is_active_for_embedding)?.id ?? '')
    : null;
  const seenEmbeddingId = useRef<string | null>(null);
  useEffect(() => {
    if (activeEmbeddingId === null) return;
    const before = seenEmbeddingId.current;
    seenEmbeddingId.current = activeEmbeddingId;
    if (before === null || before === activeEmbeddingId || !programId) return;
    const queryKey = learningCourseIndexStatusKey(programId);
    if (client.getQueryData<CourseIndexStatusDto>(queryKey)?.state === 'noEmbeddingModel') {
      void client.invalidateQueries({ queryKey, exact: true });
    }
  }, [activeEmbeddingId, client, programId]);
}

let desiredProgramId: string | null = null;

/**
 * Tells the app the course's workspace is open, so its index goes first:
 * folder builds and other courses' builds hold while it embeds. Leaving the
 * workspace, or opening another course, gives the turn back.
 */
export function useCourseIndexOpen(programId: string | null | undefined): void {
  const api = useApi();
  useEffect(() => {
    if (!programId) return undefined;
    desiredProgramId = programId;
    let disposed = false;

    void Promise.resolve(api.courseIndexOpen(programId)).then(
      () => {
        if (!disposed) return;
        // `open(programId)` finished after this workspace already closed or switched:
        // reconcile so a late `open(A)` can never outlive `close(A)` or clobber `open(B)`.
        if (desiredProgramId === null) {
          void Promise.resolve(api.courseIndexClose(programId)).catch(() => {});
        } else if (desiredProgramId !== programId) {
          void Promise.resolve(api.courseIndexOpen(desiredProgramId)).catch(() => {});
        }
      },
      () => {},
    );

    return () => {
      disposed = true;
      if (desiredProgramId === programId) {
        desiredProgramId = null;
      }
      void Promise.resolve(api.courseIndexClose(programId)).catch(() => {});
    };
  }, [api, programId]);
}

/**
 * Why lesson preparation (prepare, retry, resume) and resumed verification
 * wait for the course's index, in words that follow it live: "Waits for the
 * course index · about 11 min left". Only while it is indexing, since a
 * lesson's run waits for the embedding anyway. Source search and attaching
 * evidence never wait: each brings the index's words up to date itself and
 * searches what is embedded by meaning, the rest by words. Searching by
 * words alone (no model, or an index that cannot be read) holds nothing
 * back. Returns the reason to show beside the held control, or `undefined`.
 */
export function useEvidenceWaitsForIndex(programId: string | null | undefined): string | undefined {
  return describeIndexWait(useCourseIndexStatus(programId));
}
