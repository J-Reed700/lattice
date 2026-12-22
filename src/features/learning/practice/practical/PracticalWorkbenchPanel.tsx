import { useEffect, useRef, useState } from "react";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { Beaker, CircleHelp, LoaderCircle, Plus } from "lucide-react";

import { useApi } from '@/contexts/ApiContext';
import { ActivityBrief } from "@/features/learning/practice/practical/ActivityBrief";
import { ActivityComposer } from "@/features/learning/practice/practical/ActivityComposer";
import { ActivityShelf } from "@/features/learning/practice/practical/ActivityShelf";
import { ArtifactEditor } from "@/features/learning/practice/practical/ArtifactEditor";
import { InterviewDrill } from "@/features/learning/practice/practical/InterviewDrill";
import {
  practicalGenerationKey,
  usePracticalGenerationStore,
} from "@/features/learning/practice/practical/practicalGenerationStore";
import { isSimulationKind } from "@/features/learning/practice/practical/practicalWorkbenchHelpers";
import { RunHistory } from "@/features/learning/practice/practical/RunHistory";
import { RunOutput } from "@/features/learning/practice/practical/RunOutput";
import { RuntimeSetupPanel } from "@/features/learning/practice/practical/RuntimeSetupPanel";
import { SimulationPanel } from "@/features/learning/practice/practical/SimulationPanel";
import { useLearningLabDraft } from "@/features/learning/practice/practical/useLearningLabDraft";
import { usePracticalWorkspace } from "@/features/learning/practice/practical/usePracticalWorkspace";
import { newId, unwrap } from "@/lib/api";
import type {
  LearningLabFile,
  LearningSimulationSessionDto,
  StartLearningPracticalRunRequestDto,
  LearningInterviewRoundKind,
  LearningLessonDto,
  LearningPracticalActivityKind,
  LearningProgramDto,
} from "@/lib/bindings";
import { getErrorMessage } from "@/lib/errorUtils";

/** Asks the workbench to open the composer ready to go; a new `id` asks again. */
export type ComposerRequest = {
  id: string;
  kind: LearningPracticalActivityKind;
  brief?: string;
  interview?: {
    companyName: string | null;
    targetRole: string | null;
    roundKind: LearningInterviewRoundKind;
  };
};

export function PracticalWorkbenchPanel({
  program,
  lesson,
  activityId = null,
  openNonce,
  composer = null,
}: {
  program: LearningProgramDto;
  lesson: LearningLessonDto | null;
  activityId?: string | null;
  openNonce?: number;
  composer?: ComposerRequest | null;
}) {
  const api = useApi();
  const programId = program.summary.id;
  const query = usePracticalWorkspace(programId);
  const client = useQueryClient();
  const generationKey = lesson ? practicalGenerationKey(programId, lesson.id) : '';
  const generation = usePracticalGenerationStore((store) =>
    generationKey ? store.generations[generationKey] : undefined,
  );
  const startGeneration = usePracticalGenerationStore((store) => store.startGeneration);
  const dismissGeneration = usePracticalGenerationStore((store) => store.dismissGeneration);
  const generatePending = generation?.status === 'running';
  const generateError = generation?.status === 'failed' ? generation.error : null;
  const currentLessonIdRef = useRef<string | null>(lesson?.id ?? null);
  currentLessonIdRef.current = lesson?.id ?? null;
  const [selectedId, setSelectedId] = useState<string | null>(activityId);
  const [selectedRunId, setSelectedRunId] = useState<string | null>(null);
  const [composerOpened, setComposerOpened] = useState(false);
  const [dismissedComposerId, setDismissedComposerId] = useState<string | null>(null);
  const openRequest = composer && composer.id !== dismissedComposerId ? composer : null;
  const composerOpen = composerOpened || openRequest !== null;
  const setComposerOpen = (open: boolean) => {
    setComposerOpened(open);
    if (!open && composer) setDismissedComposerId(composer.id);
  };
  const openComposer = () => {
    if (!generatePending) setComposerOpen(true);
  };
  const newActivityRef = useRef<HTMLButtonElement>(null);
  const [runtimeSetupRequest, setRuntimeSetupRequest] = useState(0);
  const [selectedFilePath, setSelectedFilePath] = useState<string | null>(null);
  const [startingRun, setStartingRun] = useState(false);
  const startingRunRef = useRef(false);
  const [simulation, setSimulation] =
    useState<LearningSimulationSessionDto | { newAttemptFor: string } | null>(null);
  const openKey = openNonce !== undefined ? `${openNonce}:${activityId ?? ''}` : activityId;
  const [seenActivityKey, setSeenActivityKey] = useState(openKey);
  const explicitOpenGenerationRef = useRef<string | null>(
    activityId && generation?.status === 'succeeded' && generation.lessonId === lesson?.id && generation.activityId !== activityId
      ? generation.activityId
      : null,
  );
  if (openKey !== seenActivityKey) {
    setSeenActivityKey(openKey);
    if (activityId) {
      setSelectedId(activityId);
      setSelectedFilePath(null);
      setSelectedRunId(null);
      setSimulation(null);
      if (generation?.status === 'succeeded' && generation.lessonId === lesson?.id && generation.activityId !== activityId) {
        explicitOpenGenerationRef.current = generation.activityId;
      }
    }
  }
  const [runError, setRunError] = useState<string | null>(null);
  const runRequestRef = useRef<{
    fingerprint: string;
    request: StartLearningPracticalRunRequestDto;
  } | null>(null);
  const cancelRequestRef = useRef<{
    operationId: string;
    programId: string;
    runId: string;
  } | null>(null);
  const workspace = query.data;
  const activities =
    workspace?.activities.filter((item) => !lesson || item.lessonId === lesson.id) ?? [];
  const generatedActivityPresent = Boolean(
    generation && activities.some((item) => item.id === generation.activityId),
  );
  const activeActivity =
    activities.find((item) => item.id === selectedId) ?? activities[0];
  const savedSimulation = workspace?.simulations.find(
    (entry) => entry.activityId === activeActivity?.id && entry.status === "active",
  ) ?? workspace?.simulations.find((entry) => entry.activityId === activeActivity?.id) ?? null;
  const latestSelectedSimulation = simulation && !("newAttemptFor" in simulation)
    ? workspace?.simulations.find((entry) => entry.id === simulation.id && entry.revision > simulation.revision) ?? simulation
    : null;
  const activeSimulation = simulation && "newAttemptFor" in simulation
    ? simulation.newAttemptFor === activeActivity?.id ? null : savedSimulation
    : latestSelectedSimulation?.activityId === activeActivity?.id ? latestSelectedSimulation : savedSimulation;
  const capabilities = workspace?.runtimeCapabilities ?? [];
  const activeRun = workspace?.runs.find(
    (run) =>
      run.activityId === activeActivity?.id &&
      (run.status === "running" || run.status === "pending"),
  );
  const runs =
    workspace?.runs
      .filter((run) => run.activityId === activeActivity?.id)
      .sort((a, b) => b.createdAt - a.createdAt) ?? [];
  const profiles = workspace?.runtimeProfiles ?? [];
  const builtinRuntimes = workspace?.builtinRuntimes ?? [];
  const runMutation = useMutation({
    retry: false,
    mutationFn: async (request: StartLearningPracticalRunRequestDto) =>
      unwrap(await api.startLearningPracticalRun(request)),
    onSuccess: async () => {
      await query.refetch();
    },
  });
  const cancelRun = useMutation({
    retry: false,
    mutationFn: async (request: {
      operationId: string;
      programId: string;
      runId: string;
    }) => unwrap(await api.cancelLearningPracticalRun(request)),
    onSuccess: async () => {
      cancelRequestRef.current = null;
      await query.refetch();
    },
  });
  const selectedRun =
    runs.find((item) => item.id === activeRun?.id) ??
    runs.find((item) => item.id === selectedRunId) ??
    runs[0];
  const profile = profiles.find(
    (item) => item.id === activeActivity?.runtimeProfileId,
  );
  const capability = capabilities.find(
    (item) => item.engine === profile?.engine,
  );
  const builtinRuntime = builtinRuntimes.find(
    (item) => item.id === activeActivity?.builtinRuntime,
  );
  const canRunActivity =
    activeActivity?.runtimeKind === "container"
      ? Boolean(
          activeActivity.runtimeAvailable &&
          profile?.enabled &&
          capability?.available,
        )
      : activeActivity?.runtimeKind === "builtin"
        ? Boolean(activeActivity.runtimeAvailable && builtinRuntime?.available)
        : false;

  const draft = useLearningLabDraft({
    programId,
    activityId: activeActivity?.id ?? null,
    activityRevision: activeActivity?.revision ?? 0,
    starterFiles: activeActivity?.files
      .filter((file) => file.role === "starter" && file.editable)
      .map((file) => ({ path: file.path, content: file.content })) ?? [],
  });
  const draftFlushRef = useRef(draft.flush);
  draftFlushRef.current = draft.flush;
  const activeActivityIdRef = useRef<string | null>(activeActivity?.id ?? null);
  activeActivityIdRef.current = activeActivity?.id ?? null;
  // Place after useLearningLabDraft so its load effect populates context.loadPromise before flush() runs on mount.
  useEffect(() => {
    if (!generation || !lesson || generation.status !== 'succeeded' || generation.lessonId !== lesson.id) return;
    if (explicitOpenGenerationRef.current === generation.activityId) {
      explicitOpenGenerationRef.current = null;
      dismissGeneration(programId, lesson.id);
      return;
    }
    if (!generatedActivityPresent) return;
    let cancelled = false;
    void (async () => {
      if (activeActivityIdRef.current && activeActivityIdRef.current !== generation.activityId) {
        if (!await draftFlushRef.current()) return;
      }
      if (cancelled || currentLessonIdRef.current !== generation.lessonId) return;
      setSelectedId(generation.activityId);
      setSelectedRunId(null);
      setSimulation(null);
      dismissGeneration(programId, lesson.id);
    })();
    return () => { cancelled = true; };
  }, [dismissGeneration, generatedActivityPresent, generation, lesson, programId]);
  const editorFiles = draft.files;
  const selectedFile = editorFiles.find((file) => file.path === selectedFilePath) ?? editorFiles[0];

  if (query.isLoading)
    return (
      <div
        role="status"
        className="rounded-xl border border-border-subtle bg-surface p-8 text-sm text-text-muted"
      >
        <LoaderCircle className="mr-2 inline animate-spin text-accent" size={16} aria-hidden="true" />
        Loading practical workspace…
      </div>
    );
  if (query.isError || !workspace)
    return (
      <section className="rounded-xl border border-border-subtle bg-surface p-6">
        <h3 className="font-sans text-lg font-semibold tracking-tight text-text-primary">
          Labs &amp; simulations unavailable
        </h3>
        <p role="alert" className="mt-2 text-sm text-danger-fg">
          {getErrorMessage(query.error)}
        </p>
        <button
          type="button"
          onClick={() => void query.refetch()}
          className="mt-4 inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3.5 text-xs font-medium text-text-primary shadow-control hover:bg-surface-raised"
        >
          Try again
        </button>
      </section>
    );

  const beginRun = async () => {
    if (!activeActivity || !canRunActivity || startingRunRef.current || activeRun || draft.loadState !== "ready") return;
    startingRunRef.current = true;
    setStartingRun(true);
    setRunError(null);
    const filesAtStart: LearningLabFile[] = editorFiles.map((file) => ({ ...file }));
    try {
      if (!await draft.flush()) return;
      const fingerprint = JSON.stringify({
        activityId: activeActivity.id,
        revision: activeActivity.revision,
        editorFiles: filesAtStart,
      });
      let request =
        runRequestRef.current?.fingerprint === fingerprint
          ? runRequestRef.current.request
          : null;
      if (!request) {
        request = {
          operationId: newId(),
          runId: newId(),
          programId,
          activityId: activeActivity.id,
          expectedActivityRevision: activeActivity.revision,
          practiceSessionId: null,
          learnerFiles: filesAtStart,
        };
        runRequestRef.current = { fingerprint, request };
      }
      await runMutation.mutateAsync(request);
      runRequestRef.current = null;
    } catch (cause) {
      setRunError(getErrorMessage(cause));
    } finally {
      startingRunRef.current = false;
      setStartingRun(false);
    }
  };

  const output = selectedRun;

  return (
    <div className="space-y-5" data-testid="practical-workbench-panel">
      <header>
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div>
            <div className="flex items-center gap-2 text-xxs font-semibold uppercase tracking-[.16em] text-accent">
              <Beaker size={14} aria-hidden="true" /> Labs &amp; simulations
            </div>
            <h2 className="mt-1 font-sans text-xl font-semibold tracking-tight text-text-primary">
              Work through a real brief
            </h2>
            <p className="mt-1.5 max-w-2xl text-xs leading-6 text-text-secondary">
              Choose a task, work through the brief, and learn from the results.
            </p>
          </div>
          <button
            ref={newActivityRef}
            type="button"
            disabled={lesson?.preparation !== "ready" || generatePending}
            onClick={openComposer}
            className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover disabled:opacity-45"
          >
            <Plus size={14} aria-hidden="true" /> New activity
          </button>
        </div>
      </header>

      {/* The dialog can close while an activity is prepared; say what is happening, and what failed. */}
      {!composerOpen && generatePending && (
        <p role="status" className="flex items-center gap-2 rounded-xl border border-border-default bg-surface px-4 py-3 text-sm text-text-secondary">
          <LoaderCircle size={15} className="shrink-0 animate-spin text-accent" />
          {generation?.kind === "interview"
            ? "Preparing your interview… Company research and question planning can take several minutes."
            : "Preparing your activity…"}
        </p>
      )}
      {!composerOpen && generateError !== null && (
        <div role="alert" className="flex flex-wrap items-center justify-between gap-3 rounded-xl bg-danger-muted px-4 py-3 text-sm text-danger-fg">
          <span>The activity could not be prepared: {getErrorMessage(generateError)}</span>
          {lesson && (
            <button
              type="button"
              onClick={() => dismissGeneration(programId, lesson.id)}
              className="shrink-0 text-xs font-semibold underline"
            >
              Dismiss
            </button>
          )}
        </div>
      )}

      <RuntimeSetupPanel
        programId={programId}
        workspace={workspace}
        openRequest={runtimeSetupRequest}
      />

      <div className="grid min-w-0 grid-cols-1 gap-5 xl:grid-cols-[220px_minmax(0,1fr)]">
        <ActivityShelf
          lesson={lesson}
          activities={activities}
          activeActivity={activeActivity}
          generatePending={generatePending}
          onCreate={openComposer}
          onSelectActivity={async (activity) => {
            if (!await draft.flush()) return;
            setSelectedId(activity.id);
            setSelectedFilePath(null);
            setSelectedRunId(null);
            setSimulation(null);
          }}
        />

        <div className="min-w-0 space-y-4">
          {!activeActivity ? (
            <section className="grid min-h-56 place-items-center rounded-xl border border-dashed border-border-default bg-surface p-7 text-center">
              <div>
                <CircleHelp className="mx-auto h-6 w-6 text-text-muted" />
                <h3 className="mt-2.5 font-sans text-lg font-semibold tracking-tight text-text-primary">
                  Your workspace starts with an activity
                </h3>
                <p className="mt-1.5 max-w-sm text-xs leading-5 text-text-secondary">
                  Create a brief from a ready lesson to open its artifact editor
                  or role simulation.
                </p>
              </div>
            </section>
          ) : (
            <>
              <ActivityBrief activeActivity={activeActivity} />

              {activeActivity.files.length > 0 && (
                <ArtifactEditor
                  activeActivity={activeActivity}
                  draft={draft}
                  editorFiles={editorFiles}
                  selectedFile={selectedFile}
                  setSelectedFilePath={setSelectedFilePath}
                  canRunActivity={canRunActivity}
                  startingRun={startingRun}
                  runPending={runMutation.isPending}
                  activeRun={activeRun}
                  beginRun={beginRun}
                  builtinRuntime={builtinRuntime}
                  capability={capability}
                />
              )}

              {runError && (
                <p
                  role="alert"
                  className="rounded-xl bg-danger-muted p-4 text-sm text-danger-fg"
                >
                  {runError}{" "}
                  <button
                    type="button"
                    onClick={() => void beginRun()}
                    className="ml-2 font-semibold underline"
                  >
                    Try again
                  </button>
                </p>
              )}
              {output && (
                <RunOutput
                  output={output}
                  cancelling={cancelRun.isPending}
                  onCancel={() => {
                    const request =
                      cancelRequestRef.current?.runId === output.id
                        ? cancelRequestRef.current
                        : {
                            operationId: newId(),
                            programId,
                            runId: output.id,
                          };
                    cancelRequestRef.current = request;
                    cancelRun.mutate(request);
                  }}
                />
              )}
              {cancelRun.error && (
                <p
                  role="alert"
                  className="rounded-lg bg-danger-muted p-3 text-xs text-danger-fg"
                >
                  {getErrorMessage(cancelRun.error)}{" "}
                  <button
                    type="button"
                    onClick={() => {
                      const request = cancelRequestRef.current;
                      if (request) cancelRun.mutate(request);
                    }}
                    className="ml-2 font-semibold underline"
                  >
                    Try again
                  </button>
                </p>
              )}

              {isSimulationKind(activeActivity.kind) && (
                <SimulationPanel
                  key={activeActivity.id}
                  programId={programId}
                  activity={activeActivity}
                  session={activeSimulation}
                  onRestart={() => setSimulation({ newAttemptFor: activeActivity.id })}
                  onSession={(sess) => {
                    setSimulation(sess);
                    void query.refetch();
                  }}
                />
              )}
              {activeActivity.kind === "interview" && activeActivity.status === "ready" && (
                <InterviewDrill programId={programId} activity={activeActivity} />
              )}
              <RunHistory
                runs={runs}
                selectedRun={selectedRun}
                setSelectedRunId={setSelectedRunId}
              />
            </>
          )}
        </div>
      </div>
      {composerOpen && (
        <ActivityComposer
          program={program}
          lesson={lesson}
          initialBrief={openRequest?.brief}
          initialKind={openRequest?.kind}
          initialInterview={openRequest?.interview}
          profiles={profiles}
          builtinRuntimes={builtinRuntimes}
          returnFocusRef={newActivityRef}
          onClose={() => {
            setComposerOpen(false);
            if (generation?.status === 'failed' && lesson) dismissGeneration(programId, lesson.id);
          }}
          onRequestRuntimeSetup={() => {
            setComposerOpen(false);
            setRuntimeSetupRequest((request) => request + 1);
          }}
          onCreated={async (request) => {
            if (!await draft.flush()) {
              throw new Error("Save the current activity's edits before creating another activity. Close this dialog to retry saving.");
            }
            await startGeneration(api, client, request);
            if (currentLessonIdRef.current === request.lessonId) {
              setSelectedId(request.activityId);
              setSelectedRunId(null);
              setSimulation(null);
            }
          }}
        />
      )}
    </div>
  );
}
