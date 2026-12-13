import { useRef } from 'react';

import { CircleHelp, Sparkles, Unlock } from 'lucide-react';

import { TiptapViewer } from '@/components/TiptapEditor';
import { EmbeddedPracticeView } from '@/features/learning/practice/EmbeddedPracticeView';
import {
  ConfirmDialog,
  PreviousFeedback,
  ResultPanel,
  RubricPanel,
} from '@/features/learning/practice/PracticeRubricPanel';
import {
  FrozenSourceRail,
  PracticeCitations,
  sourceClosedReason,
  sourceForVersion,
  usePracticeSourceReader,
} from '@/features/learning/practice/PracticeSourceRail';
import { StatusLine } from '@/features/learning/practice/shared/StatusLine';
import { usePracticeSession } from '@/features/learning/practice/usePracticeSession';
import { AssistanceLedger, dateLabel } from '@/features/learning/practice/workbench/AssistanceLedger';
import { HELP_MODES, helpDescription, helpWord } from '@/features/learning/practice/workbench/helpModes';
import { NewAttempt } from '@/features/learning/practice/workbench/NewAttempt';
import { ProposalList } from '@/features/learning/practice/workbench/ProposalList';
import { ResponseEditor } from '@/features/learning/practice/workbench/ResponseEditor';
import { TutorConversation } from '@/features/learning/practice/workbench/TutorConversation';
import { useLearningSourceWorkspace } from '@/features/learning/sources/useLearningSources';
import { useCitationDisplayStore } from '@/features/reading/stores/citationDisplayStore';
import type {
  LearningLessonDto,
  LearningPracticeTaskKind,
  LearningProgramDto,
} from '@/lib/bindings';

export function PracticeWorkbenchPanel({
  program,
  lesson,
  taskKind = 'independent',
  embedded = false,
  attemptId = null,
  onContinue,
}: {
  program: LearningProgramDto;
  lesson: LearningLessonDto | undefined;
  taskKind?: LearningPracticeTaskKind;
  embedded?: boolean;
  attemptId?: string | null;
  onContinue?: () => void;
}) {
  const showCitations = useCitationDisplayStore((state) => state.visible);
  const programId = program.summary.id;
  const lessonId = lesson?.id ?? '';
  const sourceWorkspace = useLearningSourceWorkspace(programId);

  const sessionState = usePracticeSession({ program, lesson, taskKind, embedded, attemptId });
  const {
    sessionId,
    setSessionId,
    sessionQuery,
    session,
    summary,
    active,
    mode,
    modeChoice,
    setModeChoice,
    canTutor,
    solutionAllowed,
    sourceOpeningAllowed,
    busyState,
    busy,
    failure,
    conflict,
    solutionConfirm,
    setSolutionConfirm,
    selectedSource,
    hintUsed,
    text,
    setText,
    dirty,
    autosave,
    saveNow,
    reloadAttempt,
    startSession,
    switchMode,
    sendTutor,
    doOpenSource,
    doReveal,
    doSubmit,
    decide,
    workspace,
  } = sessionState;

  const solutionTriggerRef = useRef<HTMLButtonElement>(null);
  // One reader for the attempt, embedded or full: what it opens shows in the docked reader.
  const sourceOwner = `practice:${sessionId ?? 'new'}`;
  usePracticeSourceReader(programId, sourceOwner, selectedSource);

  const sessionList = workspace.data?.sessions ?? [];
  if (workspace.isLoading) {
    return <div role="status" className="rounded-xl border border-border-subtle bg-surface p-8 text-xs text-text-muted">Opening your practice workbench…</div>;
  }
  if (workspace.isError) {
    return (
      <div className="rounded-xl border border-border-subtle bg-surface p-6">
        <StatusLine state={{ kind: 'error', message: workspace.error.message, retry: () => void workspace.refetch() }} />
      </div>
    );
  }

  if (embedded) {
    return <EmbeddedPracticeView program={program} lesson={lesson} sessionState={sessionState} onContinue={onContinue} />;
  }

  const otherFailure = failure?.kind === 'tutor' ? null : failure;

  const openCitation = (citation: {
    sourceId: string;
    versionId: string;
    quote?: string;
    number?: number;
    support?: import('@/lib/bindings').SupportDto | null;
  }) => {
    const src = sourceForVersion(sourceWorkspace.data?.sources ?? [], citation.sourceId, citation.versionId);
    if (src) {
      void doOpenSource(src, citation.versionId, saveNow, citation.quote, {
        number: citation.number,
        support: citation.support,
      });
    }
  };

  return (
    <section className="min-w-0 space-y-5" aria-label="Grounded Practice Workbench">
      <header className="rounded-xl border border-border-subtle bg-surface p-5 sm:p-6">
        <div className="flex flex-wrap items-start justify-between gap-4">
          <div>
            <div className="flex items-center gap-2 text-xxs font-semibold uppercase tracking-[.16em] text-accent">
              <Sparkles size={14} aria-hidden="true" /> Grounded Practice Workbench
            </div>
            <h3 className="mt-1.5 font-sans text-xl font-semibold leading-tight tracking-tight text-text-primary">
              Make your thinking visible
            </h3>
            <p className="mt-1.5 max-w-2xl text-xs leading-6 text-text-secondary">
              Work on the lesson assignment, get specific feedback, and revise your response. Tutor assistance is recorded with the attempt; feedback is provisional evidence, not a mastery score.
            </p>
          </div>
          {sessionList.length > 0 && (
            <label className="min-w-0 max-w-full text-xs text-text-muted">
              Attempt history
              <select
                aria-label="Select an attempt"
                value={sessionId ?? ''}
                onChange={(event) => {
                  void saveNow().then((ok) => {
                    if (ok) setSessionId(event.target.value || null);
                  });
                }}
                className="mt-1 block h-8 w-full max-w-full rounded-lg border border-border-default bg-surface px-2.5 text-xs text-text-primary"
              >
                <option value="">Choose an attempt</option>
                {sessionList
                  .filter((item) => item.lessonId === lessonId && (item.taskKind ?? 'independent') === taskKind)
                  .map((item) => (
                    <option key={item.id} value={item.id}>
                      {item.status === 'submitted' ? 'Submitted' : 'In progress'} · {helpWord(item.mode)} · {dateLabel(item.createdAt)}
                    </option>
                  ))}
              </select>
            </label>
          )}
        </div>

        {!lesson ? (
          <p className="mt-4 rounded-lg bg-surface-sunken p-3.5 text-xs text-text-muted">
            Choose a lesson to begin a grounded attempt.
          </p>
        ) : lesson.preparation !== 'ready' ? (
          <div className="mt-4 rounded-lg border border-warning/25 bg-warning-muted/35 p-3.5">
            <p className="text-xs font-medium text-text-primary">Prepare this lesson first</p>
            <p className="mt-1 text-xs leading-5 text-text-secondary">
              The workbench uses the lesson’s prepared prompt and frozen source versions. Preparing a lesson does not create an attempt.
            </p>
          </div>
        ) : !sessionId ? (
          <NewAttempt
            choice={modeChoice}
            onChoose={setModeChoice}
            onStart={() => void startSession()}
            starting={busyState === 'starting'}
            busy={busy}
          />
        ) : sessionQuery.isLoading ? (
          <p role="status" className="mt-4 text-xs text-text-muted">Loading the selected attempt…</p>
        ) : session ? (
          <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-border-subtle pt-3.5">
            <div>
              <span className="text-xs font-semibold text-text-primary">{lesson.title}</span>
              <span className="ml-2 rounded-md bg-surface-sunken px-2 py-0.5 text-xxs uppercase tracking-wider text-text-muted">
                {summary?.status === 'submitted' ? 'Submitted' : 'In progress'}
              </span>
            </div>
            {summary?.status === 'submitted' && (
              <div className="flex flex-col items-end gap-1">
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void startSession()}
                  className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary shadow-control hover:border-border-strong hover:bg-surface-raised disabled:opacity-50"
                >
                  Revise in a new attempt
                </button>
                {busy && <p className="text-xs text-text-muted">Another action is in progress.</p>}
              </div>
            )}
          </div>
        ) : null}
      </header>

      {lesson?.preparation === 'ready' &&
        sessionId &&
        (sessionQuery.isLoading ? (
          <div role="status" className="rounded-xl border border-border-subtle bg-surface p-7 text-xs text-text-muted">
            Loading saved attempt…
          </div>
        ) : sessionQuery.isError ? (
          <div className="rounded-xl border border-border-subtle bg-surface p-5">
            <StatusLine
              state={{ kind: 'error', message: `Could not load attempt: ${sessionQuery.error.message}`, retry: () => void sessionQuery.refetch() }}
            />
          </div>
        ) : session ? (
          <div className="grid min-w-0 gap-5 xl:grid-cols-[minmax(0,1fr)_330px]">
            <div className="min-w-0 space-y-5">
              <section className="rounded-xl border border-border-subtle bg-surface p-5 sm:p-6">
                <div className="flex flex-wrap items-center justify-between gap-3">
                  <div>
                    <div className="text-xxs font-semibold uppercase tracking-[.15em] text-accent">Task prompt</div>
                    <h4 className="mt-1 font-sans text-lg font-semibold tracking-tight text-text-primary">Respond to the problem</h4>
                  </div>
                  <span className="rounded-md bg-surface-sunken px-2.5 py-1 text-xxs font-medium uppercase tracking-wider text-text-muted">
                    {helpWord(mode)} · help used is recorded
                  </span>
                </div>
                <div className="mt-4 rounded-lg bg-surface-sunken p-4 text-sm leading-7 text-text-secondary">
                  <TiptapViewer content={session.taskPrompt} />
                </div>
                <div className="mt-3 rounded-lg border-l-2 border-accent pl-3">
                  <span className="text-xxs font-semibold uppercase tracking-wider text-text-muted">Lesson objective</span>
                  <p className="mt-0.5 text-xs leading-5 text-text-secondary">{session.lessonObjective}</p>
                </div>
                <div className="mt-4 inline-flex flex-wrap gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-0.5" role="group" aria-label="Help">
                  {HELP_MODES.map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      aria-pressed={mode === item.id}
                      disabled={!active || busy}
                      onClick={() => void switchMode(item.id, saveNow)}
                      className={`inline-flex h-7 items-center rounded-md px-2.5 text-xs font-medium transition-colors disabled:cursor-default disabled:opacity-70 ${
                        mode === item.id
                          ? 'bg-surface text-text-primary shadow-control'
                          : 'text-text-secondary hover:text-text-primary'
                      }`}
                    >
                      {item.help}
                    </button>
                  ))}
                </div>
                <p className="mt-2 text-xs leading-5 text-text-muted">
                  {helpDescription(mode)}
                </p>
              </section>

              <ResponseEditor
                text={text}
                dirty={dirty}
                active={active}
                autosave={autosave}
                actionError={otherFailure?.message ?? ''}
                onRetryAction={otherFailure?.retry}
                conflict={conflict}
                busy={busy}
                submitting={busyState === 'submitting'}
                onChange={setText}
                onReload={() => void reloadAttempt()}
                onSubmit={() => void doSubmit(text, saveNow)}
              />

              {session.result && <ResultPanel result={session.result} />}

              {session.summary.revisesSessionId && <PreviousFeedback session={session} />}

              <TutorConversation
                programId={programId}
                sessionId={session.summary.id}
                turns={session.tutorTurns}
                mode={mode}
                active={active}
                canTutor={canTutor}
                busyState={busyState}
                busy={busy}
                hintUsed={hintUsed}
                showCitations={showCitations}
                sourceOpeningAllowed={sourceOpeningAllowed}
                onAsk={(kind, prompt) => sendTutor(kind, prompt, undefined, saveNow)}
                onHint={(hint) => sendTutor('hint', hint.prompt, hint.id, saveNow)}
                onOpenCitation={openCitation}
                error={failure?.kind === 'tutor' ? { message: failure.message, retry: failure.retry } : null}
              />

              {session.revealedSolution && (
                <section className="rounded-xl border border-border-subtle bg-surface p-5">
                  <div className="flex items-center gap-2 text-accent">
                    <Unlock size={15} aria-hidden="true" />
                    <h4 className="font-sans text-lg font-semibold tracking-tight text-text-primary">Worked solution revealed</h4>
                  </div>
                  <div className="mt-3 text-sm leading-7 text-text-secondary">
                    <TiptapViewer content={session.revealedSolution} />
                  </div>
                  {showCitations && session.revealedSolutionCitations.length > 0 && (
                    <PracticeCitations
                      programId={programId}
                      disabledReason={sourceClosedReason(sourceOpeningAllowed, busy)}
                      citations={session.revealedSolutionCitations}
                      onOpen={openCitation}
                    />
                  )}
                </section>
              )}

              <ProposalList
                programId={programId}
                lessonId={session.summary.lessonId}
                proposals={session.proposals}
                active={active}
                busy={busy}
                onDecide={(proposalId, accepted) => void decide(proposalId, accepted, saveNow)}
              />
            </div>

            <aside className="min-w-0 space-y-4">
              <FrozenSourceRail
                programId={programId}
                versionIds={session.summary.sourceVersionIds}
                disabledReason={sourceClosedReason(sourceOpeningAllowed, busy)}
                onOpen={(src, verId) => void doOpenSource(src, verId, saveNow)}
              />
              <RubricPanel rubric={session.rubric} result={session.result} />
              <AssistanceLedger events={session.assistance} />
              {solutionAllowed && !session.revealedSolution && (
                <section className="rounded-xl border border-border-subtle bg-surface p-4">
                  <div className="flex items-center gap-2 text-accent">
                    <CircleHelp size={15} aria-hidden="true" />
                    <h4 className="font-sans text-base font-semibold tracking-tight text-text-primary">Worked solution</h4>
                  </div>
                  <p className="mt-1.5 text-xs leading-5 text-text-secondary">
                    Revealing it records substantial assistance and adds it to your ledger. You can keep writing first.
                  </p>
                  <button
                    ref={solutionTriggerRef}
                    type="button"
                    disabled={busy}
                    onClick={() => setSolutionConfirm(true)}
                    className="mt-3 inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary shadow-control hover:border-border-strong hover:bg-surface-raised disabled:opacity-50"
                  >
                    Review reveal choice
                  </button>
                  {busy && <p className="mt-1 text-xs text-text-muted">Another action is in progress.</p>}
                </section>
              )}
            </aside>
          </div>
        ) : null)}

      {solutionConfirm && (
        <ConfirmDialog
          title="Reveal the worked solution?"
          description="This will add substantial assistance to the attempt ledger. Your current response is saved first, and the solution will remain attached to this attempt."
          confirmLabel="Reveal solution"
          pending={busy}
          onCancel={() => {
            setSolutionConfirm(false);
            window.requestAnimationFrame(() => solutionTriggerRef.current?.focus());
          }}
          onConfirm={() => void doReveal(saveNow)}
        />
      )}
    </section>
  );
}
