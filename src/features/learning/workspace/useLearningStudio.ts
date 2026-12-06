import { useCallback, useEffect, useMemo, useRef, type RefObject } from 'react';

import { type QueryClient, skipToken, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import {
  LEARNING_GENERATE_OUTLINE_KEY,
  LEARNING_OUTLINE_RUNS_KEY,
  LEARNING_PROGRAM_ROOT,
  LEARNING_PROGRAMS_KEY,
  learningCoursePlanKey,
  learningPlanKey,
  learningProgramKey,
  learningRepairOutlineKey,
} from '@/features/learning/api/learningQueryKeys';
import type VaultAPI from '@/lib/api';
import type {
  ApiError,
  LearningCourseDepth,
  LearningOutlineOutcomeDto,
  LearningOutlineProgressDto,
  LearningOutlineRunDto,
  LearningOutlineRunsSnapshotDto,
  LearningProgramDto,
  OutlineOperationKind,
  RepairLearningOutlineRequestDto,
  LearningProgramSummaryDto,
  GenerateLearningProgramRequestDto,
  AcceptLearningProgramRequestDto,
  PrepareLearningAheadRequestDto,
  PrepareLearningLessonRequestDto,
  PrepareLearningModuleRequestDto,
  CompleteLearningLessonRequestDto,
} from '@/lib/bindings';
import { failureToError } from '@/lib/errorHandling';
import type { ApiFailure } from '@/types/api/result';

import { acknowledgedOutcomes, idleOutlineOperation, type OutlineOperationState } from './outlineOperationState';

export { LEARNING_PROGRAMS_KEY, learningProgramKey } from '@/features/learning/api/learningQueryKeys';

function unwrap<T>(result: { ok: true; data: T } | ApiFailure): T {
  if (!result.ok) throw failureToError(result);
  return result.data;
}

export function useLearningPrograms() {
  const api = useApi();
  return useQuery<LearningProgramSummaryDto[]>({
    queryKey: LEARNING_PROGRAMS_KEY,
    queryFn: async () => unwrap(await api.listLearningPrograms()),
  });
}

export function useLearningProgram(id: string | null) {
  const api = useApi();
  return useQuery<LearningProgramDto>({
    queryKey: learningProgramKey(id ?? ''),
    queryFn: id ? async () => unwrap(await api.getLearningProgram(id)) : skipToken,
  });
}

function useProgramMutation<TRequest>(mutate: (request: TRequest) => ReturnType<typeof VaultAPI.getLearningProgram>) {
  const client = useQueryClient();
  return useMutation({
    retry: false,
    mutationFn: async (request: TRequest) => unwrap(await mutate(request)),
    onSuccess: async (program) => {
      client.setQueryData(learningProgramKey(program.summary.id), program);
      await Promise.all([
        client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY }),
        client.invalidateQueries({ queryKey: learningPlanKey(program.summary.id) }),
      ]);
    },
  });
}

export function useGenerateLearningProgram() {
  const api = useApi();
  return useOutlineOperation(
    LEARNING_GENERATE_OUTLINE_KEY,
    (request: GenerateLearningProgramRequestDto, options) => api.generateLearningProgram(request, options),
    {
      kind: 'generate',
      getMeta: (request) => ({ goal: request.goal, courseDepth: request.courseDepth }),
    },
  );
}
export function useRepairLearningOutline(programId: string) {
  const api = useApi();
  const key = useMemo(() => learningRepairOutlineKey(programId), [programId]);
  return useOutlineOperation(
    key,
    (request: RepairLearningOutlineRequestDto, options) => api.repairLearningOutline(request, options),
    { kind: 'repair', programId },
  );
}
/** How often the backend's runs are read while a run is followed without a live channel to it. */
const RUNS_POLL_MS = 1500;
/** The least time between refreshes of the course a running operation is writing. */
const PROGRAM_REFRESH_MS = 5000;

/** The runs one operation follows: every generation, or the repair of one course. */
type OutlineScope = { kind: OutlineOperationKind; programId?: string };

const runInScope = (scope: OutlineScope, run: LearningOutlineRunDto) =>
  scope.kind === 'generate' ? run.kind === 'generate' : run.kind === 'repair' && run.progress.programId === scope.programId;

const outcomeInScope = (scope: OutlineScope, outcome: LearningOutlineOutcomeDto) =>
  scope.kind === 'generate' ? outcome.kind === 'generate' : outcome.kind === 'repair' && outcome.programId === scope.programId;

/** The error a run recorded, as the window shows it. */
const recordedError = (error: ApiError) => failureToError({ ok: false, error: error.message, details: error });

/** Where one operation's state lives, and what to refresh around it, as the backend's runs change it. */
interface OutlineSync {
  client: QueryClient;
  key: readonly string[];
  scope: OutlineScope;
  /** The course the last adopted run reported, so its refresh is asked for once. */
  hydrated: RefObject<string | null>;
  update: (requestId: string, changes: Partial<OutlineOperationState>) => void;
  planTopics: (programId: string) => Promise<void>;
}

/** A run the backend reports, with no live channel to this window: follow it. */
function adoptRun(sync: OutlineSync, run: LearningOutlineRunDto, current: OutlineOperationState | undefined) {
  const sameRun = current?.requestId === run.requestId;
  sync.client.setQueryData<OutlineOperationState>(sync.key, {
    requestId: run.requestId,
    isPending: true,
    progress: run.progress,
    cancelling: sameRun ? current.cancelling : false,
    cancelError: sameRun ? current.cancelError : undefined,
    error: null,
    finishedProgramId: null,
    goal: run.goal ?? current?.goal ?? null,
    courseDepth: run.courseDepth ?? current?.courseDepth ?? null,
    builderFocused: sync.scope.kind === 'generate' ? (sameRun ? current.builderFocused : true) : false,
    hasLiveChannel: false,
  });
  const { programId } = run.progress;
  if (programId && sync.hydrated.current !== programId) {
    sync.hydrated.current = programId;
    void sync.client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
    void sync.client.invalidateQueries({ queryKey: learningProgramKey(programId) });
  }
}

/** The run this window was following has left the backend's list: settle it by the outcome the backend recorded. */
function endRun(sync: OutlineSync, requestId: string, outcome: LearningOutlineOutcomeDto | undefined) {
  acknowledgedOutcomes(sync.client).add(requestId);
  sync.hydrated.current = null;
  const ended: Partial<OutlineOperationState> = { requestId: null, isPending: false, cancelling: false, hasLiveChannel: false };
  if (outcome?.error) {
    sync.update(requestId, { ...ended, error: recordedError(outcome.error) });
  } else if (outcome && !outcome.cancelled && outcome.programId) {
    void sync.client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
    void sync.client.invalidateQueries({ queryKey: learningProgramKey(outcome.programId) });
    void sync.planTopics(outcome.programId);
    sync.update(requestId, { ...ended, builderFocused: false, finishedProgramId: outcome.programId });
  } else {
    void sync.client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
    sync.update(requestId, ended);
  }
}

/** The newest failure the backend recorded that this window has not reported yet: report it once. */
function reportMissedFailure(sync: OutlineSync, current: OutlineOperationState | undefined, outcomes: LearningOutlineOutcomeDto[]) {
  const reported = acknowledgedOutcomes(sync.client);
  const missed = [...outcomes]
    .reverse()
    .find((outcome) => outcomeInScope(sync.scope, outcome) && !outcome.cancelled && Boolean(outcome.error) && !reported.has(outcome.requestId));
  if (!missed?.error) return;
  reported.add(missed.requestId);
  sync.client.setQueryData<OutlineOperationState>(sync.key, {
    ...(current ?? idleOutlineOperation),
    requestId: null,
    isPending: false,
    cancelling: false,
    hasLiveChannel: false,
    builderFocused: sync.scope.kind === 'generate',
    error: recordedError(missed.error),
  });
}

/**
 * Keeps one operation's state in step with the runs the backend reports. They
 * outlive the window that started them, so a reopened draft rejoins its run,
 * and a run that ended unseen is settled once.
 */
function useOutlineRunSync(
  key: readonly string[],
  scope: OutlineScope,
  operation: OutlineOperationState,
  update: OutlineSync['update'],
  planTopics: OutlineSync['planTopics'],
) {
  const api = useApi();
  const client = useQueryClient();
  const { kind, programId } = scope;
  const hydrated = useRef<string | null>(null);
  const canListRuns = typeof api.listLearningOutlineRuns === 'function';
  const runsQuery = useQuery<LearningOutlineRunsSnapshotDto | null>({
    queryKey: LEARNING_OUTLINE_RUNS_KEY,
    queryFn: canListRuns ? async () => unwrap(await api.listLearningOutlineRuns()) : skipToken,
    staleTime: 0,
    refetchOnMount: 'always',
    retry: false,
    refetchInterval: operation.isPending && !operation.hasLiveChannel ? RUNS_POLL_MS : false,
    refetchOnWindowFocus: false,
  });
  const snapshot = runsQuery.data;
  useEffect(() => {
    if (!snapshot) return;
    const sync: OutlineSync = { client, key, scope: { kind, programId }, hydrated, update, planTopics };
    const current = client.getQueryData<OutlineOperationState>(key);
    const run = snapshot.active.find((candidate) => runInScope(sync.scope, candidate));
    if (run) {
      if (current?.hasLiveChannel && current.requestId === run.requestId) return;
      adoptRun(sync, run, current);
    } else if (current?.isPending && !current.hasLiveChannel && current.requestId) {
      const endedId = current.requestId;
      endRun(sync, endedId, snapshot.recentOutcomes.find((item) => item.requestId === endedId));
    } else if (!current?.isPending && (current?.error ?? null) === null && (current?.finishedProgramId ?? null) === null) {
      reportMissedFailure(sync, current, snapshot.recentOutcomes);
    }
  }, [client, key, kind, planTopics, programId, snapshot, update]);
}

function useOutlineOperation<T>(
  key: readonly string[],
  run: (request: T, options: { requestId: string; onProgress: (update: LearningOutlineProgressDto) => void }) => ReturnType<typeof VaultAPI.getLearningProgram>,
  descriptor: {
    kind: OutlineOperationKind;
    programId?: string;
    getMeta?: (request: T) => { goal?: string | null; courseDepth?: LearningCourseDepth | null };
  },
) {
  const api = useApi();
  const client = useQueryClient();
  const { kind, programId, getMeta } = descriptor;
  // IPC outlives the panel that started it. Keep its observable state with the
  // backend cache so reopening the draft rejoins the same request and cancel ID.
  const { data: operation = idleOutlineOperation } = useQuery<OutlineOperationState>({
    queryKey: key, queryFn: skipToken, initialData: idleOutlineOperation, gcTime: Infinity,
  });
  const planTopics = useCallback(async (targetProgramId: string) => {
    try {
      client.setQueryData(learningCoursePlanKey(targetProgramId), unwrap(await api.planLearningCourse({ programId: targetProgramId })));
    } catch {
      await client.invalidateQueries({ queryKey: learningCoursePlanKey(targetProgramId) });
    }
  }, [api, client]);
  const updateOperation = useCallback((id: string, update: Partial<OutlineOperationState>) => {
    client.setQueryData<OutlineOperationState>(key, (current) => current?.requestId === id ? { ...current, ...update } : current);
  }, [client, key]);
  useOutlineRunSync(key, { kind, programId }, operation, updateOperation, planTopics);

  const mutation = useMutation({
    // Resume is an explicit action against the saved draft revision.
    retry: false,
    mutationFn: async (request: T) => {
      if (client.getQueryData<OutlineOperationState>(key)?.isPending) throw new Error('This outline operation is already running.');
      const requestId = crypto.randomUUID();
      let firstSeenProgramId: string | null = null;
      let lastRefresh = 0;
      const meta = getMeta?.(request);
      client.setQueryData<OutlineOperationState>(key, {
        ...idleOutlineOperation,
        requestId,
        isPending: true,
        goal: meta?.goal ?? null,
        courseDepth: meta?.courseDepth ?? null,
        builderFocused: kind === 'generate',
        hasLiveChannel: true,
      });
      try {
        const program = unwrap(await run(request, { requestId, onProgress: (update) => {
          if (client.getQueryData<OutlineOperationState>(key)?.requestId !== requestId) return;
          updateOperation(requestId, { progress: update });
          if (update.programId) {
            const now = Date.now();
            if (firstSeenProgramId !== update.programId) {
              firstSeenProgramId = update.programId;
              lastRefresh = now;
              void client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
              void client.invalidateQueries({ queryKey: learningProgramKey(update.programId) });
            } else if (now - lastRefresh > PROGRAM_REFRESH_MS) {
              lastRefresh = now;
              void client.invalidateQueries({ queryKey: learningProgramKey(update.programId) });
              void client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
            }
          }
        } }));
        acknowledgedOutcomes(client).add(requestId);
        client.setQueryData(learningProgramKey(program.summary.id), program);
        updateOperation(requestId, {
          requestId: null,
          isPending: false,
          cancelling: false,
          finishedProgramId: program.summary.id,
          builderFocused: false,
          hasLiveChannel: false,
        });
        return program;
      } catch (error) {
        acknowledgedOutcomes(client).add(requestId);
        updateOperation(requestId, {
          requestId: null,
          isPending: false,
          cancelling: false,
          hasLiveChannel: false,
          error: error instanceof Error ? error : new Error(String(error)),
        });
        throw error;
      }
    },
    onSuccess: (program) => { void planTopics(program.summary.id); },
    onSettled: async () => {
      await client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
      await client.invalidateQueries({ queryKey: LEARNING_PROGRAM_ROOT });
    },
  });
  const cancel = useCallback(async () => {
    const current = client.getQueryData<OutlineOperationState>(key);
    const requestId = current?.requestId;
    if (!requestId || current.cancelling) return;
    updateOperation(requestId, { cancelling: true, cancelError: undefined });
    try {
      const accepted = unwrap(await api.cancelLearningOutline(requestId));
      if (!accepted) {
        updateOperation(requestId, { cancelling: false });
        if (!current.hasLiveChannel) void client.invalidateQueries({ queryKey: LEARNING_OUTLINE_RUNS_KEY });
      }
    } catch (error) {
      updateOperation(requestId, { cancelling: false, cancelError: error instanceof Error ? error.message : 'Could not cancel. Try again.' });
    }
  }, [api, client, key, updateOperation]);
  const resetMutation = mutation.reset;
  const reset = useCallback(() => {
    resetMutation();
    if (!client.getQueryData<OutlineOperationState>(key)?.isPending) client.setQueryData(key, idleOutlineOperation);
  }, [client, key, resetMutation]);
  const setBuilderFocused = useCallback((focused: boolean) => {
    client.setQueryData<OutlineOperationState>(key, (current) => {
      const base = current ?? idleOutlineOperation;
      return base.builderFocused === focused ? base : { ...base, builderFocused: focused };
    });
  }, [client, key]);
  const clearFinished = useCallback(() => {
    client.setQueryData<OutlineOperationState>(key, (current) => {
      if (!current || (current.finishedProgramId === null && !current.builderFocused)) return current;
      return { ...current, finishedProgramId: null, builderFocused: false };
    });
  }, [client, key]);
  const dismissError = useCallback(() => {
    client.setQueryData<OutlineOperationState>(key, (current) => {
      if (!current || current.isPending || current.error === null) return current;
      return { ...current, error: null };
    });
  }, [client, key]);
  return { ...mutation, ...operation, cancel, reset, setBuilderFocused, clearFinished, dismissError };
}

export function useAcceptLearningProgram() {
  const api = useApi();
  return useProgramMutation<AcceptLearningProgramRequestDto>(api.acceptLearningProgram);
}
export function usePrepareLearningLesson() {
  const api = useApi();
  return useProgramMutation<PrepareLearningLessonRequestDto>(api.prepareLearningLesson);
}
export function usePrepareLearningModule() {
  const api = useApi();
  return useProgramMutation<PrepareLearningModuleRequestDto>(api.prepareLearningModule);
}
export function usePrepareLearningAhead() {
  const api = useApi();
  return useProgramMutation<PrepareLearningAheadRequestDto>(api.prepareLearningAhead);
}
export function useCompleteLearningLesson() {
  const api = useApi();
  return useProgramMutation<CompleteLearningLessonRequestDto>(api.completeLearningLesson);
}
