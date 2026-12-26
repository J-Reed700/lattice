import { create } from 'zustand';

import { newId } from '@/lib/api';
import type * as Wire from '@/lib/bindings';
import { getErrorMessage } from '@/lib/errorUtils';
import { listJobs, onJobStatus } from '@/shared/jobs/jobs';

import { programApi } from './programApi';
import { sessionApi } from '../../session/sessionApi';

import type { CodingBuildChoice } from './CodingEntry';

export const PRACTICE_BUILD_JOB_KIND = 'learning.practice_build';

export type CodingBuildPhase =
  | { kind: 'building' }
  | { kind: 'built' }
  | { kind: 'starting' }
  | { kind: 'ready'; sessionId: string }
  | { kind: 'failed'; message: string; stage: 'build' | 'start' };

export interface CodingBuildHandle {
  programId: string;
  choice: CodingBuildChoice;
  operationId: string;
  startOperationId: string;
  jobId: string | null;
  step: number;
  phase: CodingBuildPhase;
  activityId: string | null;
  seenJobs: Record<string, Wire.JobDto>;
}

export function isCodingBuildSubject(subjectId: string | null | undefined, programId: string): boolean {
  return subjectId === `${programId}:coding` || subjectId === programId;
}

export function isCodingBuildActive(handle: CodingBuildHandle | undefined): boolean {
  return Boolean(handle && (handle.phase.kind === 'building' || handle.phase.kind === 'starting'));
}

export function sameCodingBuildChoice(a: CodingBuildChoice, b: CodingBuildChoice): boolean {
  return (
    (a.lessonId ?? null) === (b.lessonId ?? null) &&
    a.form === b.form &&
    a.setting === b.setting &&
    a.language === b.language &&
    a.difficulty === b.difficulty &&
    (a.focus ?? null) === (b.focus ?? null) &&
    (a.budgetSeconds ?? null) === (b.budgetSeconds ?? null)
  );
}

export async function listActivePracticeBuildJob(programId: string): Promise<Wire.JobDto | null> {
  try {
    // Wait for any discarded in-flight startBuild to record its ignored job ID
    // and request backend cancellation before scanning backend jobs.
    await awaitPendingDiscardStarts(programId);
    const jobs = await listJobs([PRACTICE_BUILD_JOB_KIND]);
    if (!Array.isArray(jobs)) return null;
    const ignored = useCodingBuildStore.getState().ignoredJobIds[programId];
    return (
      jobs.find(
        (job) =>
          isCodingBuildSubject(job.subjectId, programId) &&
          !ignored?.[job.id] &&
          (job.status === 'pending' || job.status === 'running'),
      ) ?? null
    );
  } catch {
    return null;
  }
}

/** Stops an abandoned build on the backend; one that already finished is left alone. */
function cancelAbandonedBuild(jobId: string) {
  void programApi.cancelBuild(jobId).catch((error: unknown) => {
    console.warn('[codingBuildStore] Could not cancel the abandoned build:', getErrorMessage(error));
  });
}

let listenerUnsubscribe: (() => void) | null = null;
const buildRequestTokens = new Map<string, number>();
const sessionRequestTokens = new Map<string, number>();
const inFlightBuildPrograms = new Set<string>();
const inFlightStartBuilds = new Map<string, Promise<void>>();
const pendingDiscardStarts = new Map<string, Set<Promise<void>>>();
const startingSessionPrograms = new Set<string>();

function trackPendingDiscardStart(programId: string, startPromise: Promise<void>) {
  let set = pendingDiscardStarts.get(programId);
  if (!set) {
    set = new Set();
    pendingDiscardStarts.set(programId, set);
  }
  const tracked = startPromise.catch(() => undefined).finally(() => {
    const current = pendingDiscardStarts.get(programId);
    current?.delete(tracked);
    if (current?.size === 0) pendingDiscardStarts.delete(programId);
  });
  set.add(tracked);
}

async function awaitPendingDiscardStarts(programId: string): Promise<void> {
  while (true) {
    const pending = pendingDiscardStarts.get(programId);
    if (!pending?.size) return;
    await Promise.all([...pending]);
  }
}

function ensureGlobalJobListener() {
  if (listenerUnsubscribe) return;
  try {
    if (typeof onJobStatus !== 'function') return;
    listenerUnsubscribe = onJobStatus((job) => {
      useCodingBuildStore.getState().receiveJobStatus(job);
    });
  } catch {
    // Tests that partially mock '@/shared/jobs/jobs' only provide useJobStatus.
  }
}

interface CodingBuildStore {
  handles: Record<string, CodingBuildHandle>;
  ignoredJobIds: Record<string, Record<string, true>>;
  ensureBuild: (programId: string, choice: CodingBuildChoice, forceNew?: boolean) => Promise<void>;
  attachBackendJob: (programId: string, job: Wire.JobDto, fallbackChoice: CodingBuildChoice) => void;
  receiveJobStatus: (job: Wire.JobDto) => void;
  startSessionForBuild: (programId: string) => Promise<string | null>;
  clearHandle: (programId: string) => void;
  discardBuild: (programId: string) => void;
}

export const useCodingBuildStore = create<CodingBuildStore>((set, get) => {
  const patchHandle = (programId: string, updater: (handle: CodingBuildHandle) => CodingBuildHandle) => {
    set((state) => {
      const current = state.handles[programId];
      if (!current) return state;
      return {
        handles: {
          ...state.handles,
          [programId]: updater(current),
        },
      };
    });
  };

  const applyJobToHandle = (programId: string, job: Wire.JobDto) => {
    const current = get().handles[programId];
    if (!current) return;
    if (current.jobId !== job.id) return;

    if (job.status === 'completed') {
      if (job.resultRef) {
        patchHandle(programId, (handle) => ({
          ...handle,
          step: job.progressCurrent,
          activityId: job.resultRef,
          phase: handle.phase.kind === 'starting' || handle.phase.kind === 'ready' ? handle.phase : { kind: 'built' },
        }));
      } else {
        patchHandle(programId, (handle) => ({
          ...handle,
          step: job.progressCurrent,
          phase: {
            kind: 'failed',
            message: job.error ?? 'The built problem could not be opened.',
            stage: 'build',
          },
        }));
      }
      return;
    }

    if (job.status === 'failed' || job.status === 'cancelled' || job.status === 'interrupted') {
      patchHandle(programId, (handle) => ({
        ...handle,
        step: job.progressCurrent,
        phase: {
          kind: 'failed',
          message: job.error ?? 'The problem could not be built.',
          stage: 'build',
        },
      }));
      return;
    }

    patchHandle(programId, (handle) => ({
      ...handle,
      step: job.progressCurrent,
    }));
  };

  return {
    handles: {},
    ignoredJobIds: {},

    attachBackendJob: (programId, job, fallbackChoice) => {
      ensureGlobalJobListener();
      set((state) => {
        const existing = state.handles[programId];
        if (existing?.jobId === job.id) return state;
        return {
          handles: {
            ...state.handles,
            [programId]: {
              programId,
              choice: existing?.choice ?? fallbackChoice,
              operationId: existing?.operationId ?? newId(),
              startOperationId: existing?.startOperationId ?? newId(),
              jobId: job.id,
              step: job.progressCurrent,
              phase:
                job.status === 'failed' || job.status === 'cancelled' || job.status === 'interrupted'
                  ? { kind: 'failed', message: job.error ?? 'The problem could not be built.', stage: 'build' }
                  : job.status === 'completed'
                    ? job.resultRef
                      ? { kind: 'built' }
                      : { kind: 'failed', message: job.error ?? 'The built problem could not be opened.', stage: 'build' }
                    : { kind: 'building' },
              activityId: job.resultRef ?? null,
              seenJobs: { [job.id]: job },
            },
          },
        };
      });
    },

    ensureBuild: async (programId, choice, forceNew = false) => {
      ensureGlobalJobListener();
      const existing = get().handles[programId];
      if (!forceNew && existing) {
        if (
          existing.phase.kind === 'building'
          || existing.phase.kind === 'starting'
          || existing.phase.kind === 'built'
          || (existing.phase.kind === 'ready' && sameCodingBuildChoice(existing.choice, choice))
        ) {
          return;
        }
        if (existing.phase.kind === 'failed') {
          return;
        }
      }
      if (!forceNew && inFlightBuildPrograms.has(programId)) return;
      const requestToken = (buildRequestTokens.get(programId) ?? 0) + 1;
      buildRequestTokens.set(programId, requestToken);
      inFlightBuildPrograms.add(programId);

      try {
        if (!forceNew) {
          const runningJob = await listActivePracticeBuildJob(programId);
          if (buildRequestTokens.get(programId) !== requestToken) return;
          if (runningJob) {
            get().attachBackendJob(programId, runningJob, choice);
            return;
          }
        }

        const operationId = newId();
        const startOperationId = newId();
        set((state) => ({
          handles: {
            ...state.handles,
            [programId]: {
              programId,
              choice,
              operationId,
              startOperationId,
              jobId: null,
              step: 0,
              phase: { kind: 'building' },
              activityId: null,
              seenJobs: {},
            },
          },
        }));

        let resolveStartSettled!: () => void;
        const startSettled = new Promise<void>((resolve) => {
          resolveStartSettled = resolve;
        });
        inFlightStartBuilds.set(programId, startSettled);

        let result: Awaited<ReturnType<typeof programApi.startBuild>>;
        try {
          result = await programApi.startBuild({
            operationId,
            programId,
            lessonId: choice.lessonId ?? null,
            form: choice.form,
            language: choice.language,
            difficulty: choice.difficulty,
            focus: choice.focus ?? null,
          });
        } catch (error) {
          if (inFlightStartBuilds.get(programId) === startSettled) {
            inFlightStartBuilds.delete(programId);
          }
          resolveStartSettled();
          throw error;
        }
        if (buildRequestTokens.get(programId) !== requestToken) {
          // Discarded while the build was being queued: stop it and record its
          // job ID before releasing discard waiters so it can never re-attach.
          cancelAbandonedBuild(result.jobId);
          set((state) => ({
            ignoredJobIds: {
              ...state.ignoredJobIds,
              [programId]: { ...(state.ignoredJobIds[programId] ?? {}), [result.jobId]: true },
            },
          }));
          if (inFlightStartBuilds.get(programId) === startSettled) {
            inFlightStartBuilds.delete(programId);
          }
          resolveStartSettled();
          return;
        }
        if (inFlightStartBuilds.get(programId) === startSettled) {
          inFlightStartBuilds.delete(programId);
        }
        resolveStartSettled();

        patchHandle(programId, (handle) => {
          if (handle.operationId !== operationId) return handle;
          return { ...handle, jobId: result.jobId };
        });

        const updated = get().handles[programId];
        const early = updated?.seenJobs[result.jobId];
        if (early) {
          applyJobToHandle(programId, early);
        }
      } catch (error) {
        if (buildRequestTokens.get(programId) !== requestToken) return;
        patchHandle(programId, (handle) => ({
          ...handle,
          phase: { kind: 'failed', message: getErrorMessage(error), stage: 'build' },
        }));
      } finally {
        if (buildRequestTokens.get(programId) === requestToken) {
          inFlightBuildPrograms.delete(programId);
        }
      }
    },

    receiveJobStatus: (job) => {
      const state = get();
      for (const [programId, handle] of Object.entries(state.handles)) {
        if (handle.jobId === job.id || (handle.jobId === null && isCodingBuildSubject(job.subjectId, programId))) {
          patchHandle(programId, (current) => ({
            ...current,
            seenJobs: { ...current.seenJobs, [job.id]: job },
          }));
          if (handle.jobId === job.id) {
            applyJobToHandle(programId, job);
          }
        }
      }
    },

    startSessionForBuild: async (programId) => {
      const current = get().handles[programId];
      if (!current?.activityId) return null;
      if (startingSessionPrograms.has(programId)) return null;
      const sessionToken = (sessionRequestTokens.get(programId) ?? 0) + 1;
      sessionRequestTokens.set(programId, sessionToken);
      startingSessionPrograms.add(programId);

      patchHandle(programId, (handle) => ({
        ...handle,
        phase: { kind: 'starting' },
      }));

      try {
        const session = await sessionApi.startSession({
          operationId: current.startOperationId,
          programId,
          activityId: current.activityId,
          setting: current.choice.setting,
          budgetSeconds: current.choice.budgetSeconds ?? null,
        });
        if (sessionRequestTokens.get(programId) !== sessionToken) return null;
        patchHandle(programId, (handle) => ({
          ...handle,
          phase: { kind: 'ready', sessionId: session.sessionId },
        }));
        return session.sessionId;
      } catch (error) {
        if (sessionRequestTokens.get(programId) !== sessionToken) return null;
        patchHandle(programId, (handle) => ({
          ...handle,
          phase: { kind: 'failed', message: getErrorMessage(error), stage: 'start' },
        }));
        return null;
      } finally {
        if (sessionRequestTokens.get(programId) === sessionToken) {
          startingSessionPrograms.delete(programId);
        }
      }
    },

    clearHandle: (programId) => {
      buildRequestTokens.set(programId, (buildRequestTokens.get(programId) ?? 0) + 1);
      sessionRequestTokens.set(programId, (sessionRequestTokens.get(programId) ?? 0) + 1);
      inFlightBuildPrograms.delete(programId);
      startingSessionPrograms.delete(programId);
      set((state) => {
        if (!(programId in state.handles)) return state;
        const next = { ...state.handles };
        delete next[programId];
        return { handles: next };
      });
    },

    discardBuild: (programId) => {
      const handle = get().handles[programId];
      const jobId = handle?.jobId ?? null;
      if (jobId && handle?.phase.kind === 'building') cancelAbandonedBuild(jobId);
      const activeStart = inFlightStartBuilds.get(programId);
      if (activeStart) {
        inFlightStartBuilds.delete(programId);
        trackPendingDiscardStart(programId, activeStart);
      }
      buildRequestTokens.set(programId, (buildRequestTokens.get(programId) ?? 0) + 1);
      sessionRequestTokens.set(programId, (sessionRequestTokens.get(programId) ?? 0) + 1);
      inFlightBuildPrograms.delete(programId);
      startingSessionPrograms.delete(programId);
      set((state) => {
        const nextHandles = { ...state.handles };
        delete nextHandles[programId];
        const nextIgnored = jobId
          ? {
              ...state.ignoredJobIds,
              [programId]: { ...(state.ignoredJobIds[programId] ?? {}), [jobId]: true as const },
            }
          : state.ignoredJobIds;
        return { handles: nextHandles, ignoredJobIds: nextIgnored };
      });
    },
  };
});

export function resetCodingBuildStore() {
  buildRequestTokens.clear();
  sessionRequestTokens.clear();
  inFlightBuildPrograms.clear();
  inFlightStartBuilds.clear();
  pendingDiscardStarts.clear();
  startingSessionPrograms.clear();
  if (listenerUnsubscribe) {
    listenerUnsubscribe();
    listenerUnsubscribe = null;
  }
  useCodingBuildStore.setState({ handles: {}, ignoredJobIds: {} });
}
