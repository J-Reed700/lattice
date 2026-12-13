import { useEffect, useId, useMemo, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { AlertCircle, ChevronDown, ChevronUp, CirclePause, ClipboardCheck, LoaderCircle, Save, X } from 'lucide-react';

import { PlainError } from '@/components/PlainError';
import { WaitingNotice } from '@/components/WaitingNotice';
import { useCancelLearningGenerationJob, useRetryLearningGenerationJob } from '@/features/learning/curriculum/useLearningPlan';
import { PREPARATION_PHASES, callsLine, preparationDuration, preparationState, stageText, statementsLine } from '@/features/learning/lessons/lessonPreparationActivity';
import { LessonPreparationCurrentStep } from '@/features/learning/lessons/LessonPreparationCurrentStep';
import { claimsNeedYou, jobTallyLine } from '@/features/learning/lessons/review/claimReviewCopy';
import { isWaitingForYou, reviewHold, type ReviewHold } from '@/features/learning/lessons/review/claimReviewPresentation';
import { useLessonClaimReview } from '@/features/learning/lessons/review/useLessonClaimReview';
import { useEvidenceWaitsForIndex } from '@/features/learning/sources/useCourseIndexStatus';
import { LEARNING_PROGRAMS_KEY, learningProgramKey } from '@/features/learning/workspace/useLearningStudio';
import type { LearningGenerationJob } from '@/lib/bindings';
import { jobErrorToError } from '@/lib/errorHandling';

const workflow = ['References', 'Draft', 'Teaching review', 'Coverage & examples', 'Fact checks & repairs', 'Publish'];

/** "Re-checking 81 claims against 72 new references". */
function recheckLine(references: number, claims: number): string {
  return `Re-checking ${claims} ${claims === 1 ? 'statement' : 'statements'} against ${references} new ${references === 1 ? 'reference' : 'references'}`;
}

/** A finished job's lessons are new course content: reload the course. */
export function useReloadWhenPrepared(job: LearningGenerationJob | undefined, programId: string) {
  const client = useQueryClient();
  useEffect(() => {
    if (job?.status !== 'completed') return;
    void client.invalidateQueries({ queryKey: learningProgramKey(programId) });
    void client.invalidateQueries({ queryKey: LEARNING_PROGRAMS_KEY });
  }, [client, job?.id, job?.status, programId]);
}

export type ReviewOpener = (programId: string, lessonId: string) => void;

const HOLD_WORDS: Record<Exclude<ReviewHold, 'claims'>, string> = {
  audit: 'waiting for the independent check',
  audit_stop: 'waiting for the independent check',
  resolved: 'everything is resolved · resume to publish',
};

/** One held lesson: "<title> — 33 statements need you · Review". Never a failure, never the claims themselves. */
function HeldLessonLine({ programId, lessonId, title, onReview }: { programId: string; lessonId: string; title: string; onReview?: ReviewOpener }) {
  const review = useLessonClaimReview(programId, lessonId).data;
  const waiting = review?.claims.filter(isWaitingForYou).length ?? null;
  const hold = review && waiting != null ? reviewHold(review, waiting) : 'claims';
  const state = review?.state === 'stopped' ? 'stopped with a cause to fix'
    : hold === 'claims' ? waiting ? claimsNeedYou(waiting) : 'waiting for you' : HOLD_WORDS[hold];
  return <li className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
    <p className="flex min-w-0 items-center gap-2 text-sm text-text-primary">
      <ClipboardCheck size={16} className="shrink-0 text-accent" aria-hidden="true" />
      <span className="min-w-0 wrap-break-word"><span className="font-medium">{title}</span> <span className="text-text-secondary">— {state}</span></span>
    </p>
    {onReview && <button type="button" onClick={() => onReview(programId, lessonId)} className="inline-flex h-8 items-center rounded-lg bg-action px-3 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover">Review</button>}
  </li>;
}

/**
 * The lesson preparation job on the course page (UI design §2.2): one status
 * line, the progress bar, Pause/Resume, and everything else behind Details.
 * A lesson held for review is a line that leads to the review screen.
 */
export function LessonPreparationStatus({
  job,
  queuedMore = 0,
  failedJobs = [],
  pending,
  programId,
  revision,
  error,
  expanded: heldExpanded,
  onExpandedChange,
  lessonTitles,
  onReview,
  onManageQueue,
  dismissedJobIds,
  onDismissJobs,
  onMinimize,
}: {
  job?: LearningGenerationJob; pending: boolean; programId: string; revision: number; error?: string;
  /** Lesson jobs waiting behind this one. */
  queuedMore?: number;
  /** Other failed lesson jobs in the course queue not already represented by `job`. */
  failedJobs?: LearningGenerationJob[];
  // A parent that unmounts the panel (the course tabs) holds this, so an opened Details survives a tab switch.
  expanded?: boolean; onExpandedChange?: (expanded: boolean) => void;
  /** Lesson titles by id, for lessons the job holds for review. */
  lessonTitles?: Record<string, string>;
  /** Opens a held lesson's review screen. */
  onReview?: ReviewOpener;
  /** Opens the Lesson Preparation Control Center drawer. */
  onManageQueue?: () => void;
  /** Failed job IDs dismissed from the inline banner (still visible in the Control Center queue). */
  dismissedJobIds?: ReadonlySet<string>;
  onDismissJobs?: (jobIds: string[]) => void;
  /** Collapses the inline preparation banner into the top Preparation toolbar strip. */
  onMinimize?: () => void;
}) {
  const cancel = useCancelLearningGenerationJob();
  const retry = useRetryLearningGenerationJob();
  // Retrying or resuming reads the course's evidence; pausing never waits.
  // The reason, with the time left, sits beside the held button.
  const waitsForIndex = useEvidenceWaitsForIndex(programId);
  const indexWaitId = useId();
  const [now, setNow] = useState(Date.now());
  const [ownExpanded, setOwnExpanded] = useState(false);
  const [failedListExpanded, setFailedListExpanded] = useState(false);
  const [ownDismissed, setOwnDismissed] = useState<Set<string>>(() => new Set());
  const expanded = heldExpanded ?? ownExpanded;
  const setExpanded = onExpandedChange ?? setOwnExpanded;
  const dismissed = dismissedJobIds ?? ownDismissed;
  const dismissJobs = (ids: string[]) => {
    if (ids.length === 0) return;
    if (onDismissJobs) {
      onDismissJobs(ids);
      return;
    }
    setOwnDismissed((prev) => new Set([...prev, ...ids]));
  };
  const detailsId = useId();
  const failedListId = useId();

  const rawState = preparationState(job, pending);
  const effectiveJob =
    job && !rawState.active && !rawState.paused && job.status === 'failed' && dismissed.has(job.id)
      ? undefined
      : job;
  const extraFailed = useMemo(
    () => failedJobs.filter((item) => !dismissed.has(item.id)),
    [failedJobs, dismissed],
  );

  // Cancelling a lesson attempt preserves its draft/checkpoints and prevents
  // automatic dispatch (`paused`). Retrying it resumes that saved work in a new attempt.
  const { active, paused, queued, reconnecting, phase, held } = preparationState(effectiveJob, pending);
  const activity = effectiveJob?.activity;
  useEffect(() => {
    if (!active) return;
    const timer = window.setInterval(() => setNow(Date.now()), 1000);
    return () => window.clearInterval(timer);
  }, [active]);
  useReloadWhenPrepared(effectiveJob, programId);

  const minimizeButton = onMinimize ? (
    <button
      type="button"
      onClick={onMinimize}
      aria-label="Minimize lesson preparation"
      title="Minimize preparation banner"
      className="inline-flex h-7 w-7 shrink-0 items-center justify-center rounded-lg text-text-muted transition-colors hover:bg-surface-raised hover:text-text-primary"
    >
      <ChevronUp size={14} aria-hidden="true" />
    </button>
  ) : null;

  // Lessons held for review are not a failure: one line each, leading to the review screen (§6.1).
  if (effectiveJob && held.length > 0) {
    return <section aria-label="Lesson preparation" className="my-2 flex flex-wrap items-center justify-between gap-3 rounded-xl border border-accent/25 bg-accent/5 px-3.5 py-2.5">
      <ul className="min-w-0 flex-1 space-y-1.5">{held.map((lessonId) => <HeldLessonLine key={lessonId} programId={programId} lessonId={lessonId}
        title={lessonTitles?.[lessonId] ?? (held.length === 1 ? activity?.lessonTitle : null) ?? 'A lesson'} onReview={onReview} />)}</ul>
      <div className="flex items-center gap-1.5">
        {onManageQueue && (
          <button type="button" onClick={onManageQueue} className="h-7 shrink-0 rounded-lg border border-border-default bg-surface px-2.5 text-xs font-medium text-text-primary shadow-2xs transition-colors hover:bg-surface-raised">Manage queue</button>
        )}
        {minimizeButton}
      </div>
    </section>;
  }
  if (!active && (!effectiveJob || effectiveJob.status === 'completed') && extraFailed.length === 0) return null;

  const primaryIsFailed = Boolean(effectiveJob && !active && !paused && effectiveJob.status === 'failed');
  // When 2+ jobs have failed and nothing is currently running/paused, bundle them into one collapsible failed summary.
  const bundlePrimaryIntoFailedList = primaryIsFailed && extraFailed.length > 0;
  const displayedFailedJobs = bundlePrimaryIntoFailedList
    ? [effectiveJob!, ...extraFailed]
    : extraFailed;

  const elapsed = Math.max(0, (now - (effectiveJob?.startedAt ?? effectiveJob?.createdAt ?? now)) / 1000);
  const request = (jobId = effectiveJob!.id) => ({ operationId: crypto.randomUUID(), programId, jobId, expectedRevision: revision });
  const actionError = cancel.error ?? retry.error;
  const hasChecks = activity && activity.checksTotal > 0;
  const remaining = hasChecks ? Math.max(0, activity.checksTotal - activity.checksCompleted) : 0;
  const currentChecks = active && !queued && activity?.phase === 'evidence';
  // Research saved references; this step of the pass checks claims again against them.
  const recheck = currentChecks && activity?.newReferences != null ? recheckLine(activity.newReferences, activity.checksTotal) : null;
  const bar = hasChecks ? { label: 'Statement checks this pass', value: activity.checksCompleted, max: activity.checksTotal, text: `${activity.checksCompleted} of ${activity.checksTotal} checked` } : null;
  // The plan: what the statements were sorted into, and the calls made so far beside the most there can be.
  const calls = activity ? callsLine(activity) : null;
  const showCurrentStep = active && !queued && Boolean(activity);
  const lesson = activity?.lessonTitle;
  const step = phase ? workflow[phase.group] : null;
  const statusLine = reconnecting ? `Preparation will resume automatically${lesson ? ` · ${lesson}` : ''}`
    : active ? `Preparing ${lesson ?? 'your lesson'} · ${queued ? 'Queued' : step ?? 'Starting'}${queuedMore > 0 ? ` · ${queuedMore} more queued` : ''}`
    : paused ? `Lesson preparation paused${phase ? ` · at ${phase.title.toLowerCase()}` : ''}${lesson ? ` · ${lesson}` : ''}`
    : `Lesson preparation ${effectiveJob?.status}${lesson ? ` · ${lesson}` : ''}`;
  const showPrimary = !bundlePrimaryIntoFailedList && (Boolean(effectiveJob && effectiveJob.status !== 'completed') || pending);
  const showWorkflowDetails = active || paused;
  const collapseFailedGroup = displayedFailedJobs.length > 1;
  const firstFailedTitle = displayedFailedJobs[0]
    ? (displayedFailedJobs[0].activity?.lessonTitle ?? lessonTitles?.[displayedFailedJobs[0].lessonIds?.[0] ?? ''])
    : undefined;

  return <section aria-label="Lesson preparation" className="my-2 rounded-xl border border-border-default bg-surface px-3.5 py-2.5 shadow-2xs">
    {showPrimary && <>
    <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1.5">
      <p className="flex min-w-0 flex-1 items-center gap-2 text-xs font-medium text-text-primary">
        {active && !reconnecting ? <LoaderCircle size={14} className="shrink-0 animate-spin text-accent motion-reduce:animate-none" aria-hidden="true" /> : <CirclePause size={14} className="shrink-0 text-accent" aria-hidden="true" />}
        <span role="status" className="min-w-0 wrap-break-word">{statusLine}</span>
        {active && <><span aria-hidden="true" className="text-text-muted">·</span><span className="shrink-0 font-normal tabular-nums text-text-secondary" aria-live="off">{reconnecting ? 'Waiting to retry' : queued ? 'Waiting for a slot' : preparationDuration(elapsed)}</span></>}
      </p>
      <div className="flex flex-wrap items-center gap-1.5">
        {effectiveJob && <>
          <button type="button" disabled={cancel.isPending || retry.isPending || (!active && Boolean(waitsForIndex))} aria-describedby={!active && waitsForIndex ? indexWaitId : undefined} onClick={() => {
            cancel.reset(); retry.reset();
            if (active) cancel.mutate(request()); else retry.mutate(request());
          }} className="h-7 rounded-lg border border-border-default bg-surface-raised/60 px-2.5 text-xs font-medium text-text-primary transition-colors hover:bg-surface-raised disabled:opacity-50">{cancel.isPending ? 'Pausing…' : retry.isPending ? paused ? 'Resuming…' : 'Retrying…' : active ? 'Pause lesson preparation' : paused ? 'Resume lesson preparation' : 'Retry lesson preparation'}</button>
          {onManageQueue && <button type="button" onClick={onManageQueue} className="h-7 rounded-lg border border-border-subtle bg-bg px-2.5 text-xs font-medium text-text-secondary transition-colors hover:border-border-default hover:text-text-primary">Manage queue</button>}
          {showWorkflowDetails && <button type="button" aria-expanded={expanded} aria-controls={detailsId} onClick={() => setExpanded(!expanded)} className="inline-flex h-7 items-center gap-1 rounded-lg px-2 text-xs font-medium text-text-secondary transition-colors hover:bg-surface-raised hover:text-text-primary">Details<ChevronDown size={13} className={expanded ? 'rotate-180' : ''} aria-hidden="true" /></button>}
          {primaryIsFailed && (
            <button
              type="button"
              onClick={() => dismissJobs([effectiveJob.id])}
              aria-label="Dismiss failed preparation"
              title="Dismiss from lesson view"
              className="inline-flex h-7 items-center gap-1 rounded-lg px-2 text-xs font-medium text-text-muted transition-colors hover:bg-surface-raised hover:text-text-primary"
            >
              <X size={13} aria-hidden="true" />
              <span>Dismiss</span>
            </button>
          )}
        </>}
        {minimizeButton && (
          <>
            {effectiveJob && <span aria-hidden="true" className="mx-0.5 h-3.5 w-px bg-border-subtle" />}
            {minimizeButton}
          </>
        )}
      </div>
    </div>
    {!active && waitsForIndex && <p id={indexWaitId} className="mt-1 text-xs tabular-nums text-text-secondary">{waitsForIndex}</p>}
    {currentChecks && bar && <div role="progressbar" aria-label={bar.label} aria-valuenow={bar.value} aria-valuemin={0} aria-valuemax={bar.max} aria-valuetext={`${bar.text}${calls ? `; ${calls}` : ''}; ${activity.checksReused} saved checks reused`} className="mt-2 h-1.5 overflow-hidden rounded-full bg-surface-sunken"><div className="h-full rounded-full bg-accent transition-[width] motion-reduce:transition-none" style={{ width: `${Math.min(100, bar.value / bar.max * 100)}%` }} /></div>}
    {actionError && <p role="alert" className="mt-1.5 text-xs text-danger-fg">{actionError.message}</p>}
    {reconnecting && effectiveJob?.error && <WaitingNotice code={effectiveJob.errorCode} raw={effectiveJob.error} />}
    {!active && !paused && (effectiveJob?.error
      ? <PlainError error={jobErrorToError(effectiveJob)} className="mt-1.5 text-xs leading-5 text-danger-fg" />
      : <p role="alert" className="mt-1.5 text-xs leading-5 text-danger-fg">{error || 'Preparation stopped. Your draft and completed checkpoints remain saved.'}</p>)}
    {showWorkflowDetails && expanded && <div id={detailsId} className="mt-3 space-y-4 border-t border-border-subtle pt-3">
      {showCurrentStep && effectiveJob ? <LessonPreparationCurrentStep job={effectiveJob} now={now} /> : <div>
        <h4 className="text-base font-semibold text-text-primary">{paused ? phase ? `Paused at: ${phase.title}` : 'Saved work is available' : reconnecting ? 'Preparation interrupted' : queued ? 'Waiting for a preparation slot' : phase?.title ?? (active ? 'Starting lesson preparation' : 'Saved work is available')}</h4>
        <p className="mt-2 text-sm leading-6 text-text-secondary">{paused ? 'Preparation stays paused until you choose Resume, even after reopening the app. Your draft and completed checkpoints are saved.' : reconnecting ? null : queued ? 'Your request is saved. Preparation continues automatically when a worker is available.' : phase?.detail ?? 'Preparation includes writing, reviewing the teaching and answer keys, and checking factual statements against saved references.'}</p>
        {reconnecting && phase && <p className="mt-2 text-xs leading-5 text-text-secondary">Last step: {phase.title}. When preparation resumes, it reuses completed checks and repeats unfinished work.</p>}
        {!paused && <p className="mt-2 wrap-break-word text-xs leading-5 text-text-muted" aria-live="polite">{effectiveJob?.progressMessage ? stageText(effectiveJob.activity, effectiveJob.progressMessage) : 'Saving the preparation request…'}</p>}
        {paused && <p className="mt-2 text-xs leading-5 text-text-secondary">Lesson writing and fact-checking use the main model in Settings. Changing only the utility model does not change these checks. Switching the main model currently starts drafting and verification again.</p>}
      </div>}
      {effectiveJob && effectiveJob.progressTotal > 1 && <p className="text-xs text-text-muted">{effectiveJob.progressCompleted}/{effectiveJob.progressTotal} lessons staged · Publication follows verification.</p>}
      <ol aria-label="Preparation workflow" className="grid grid-cols-2 gap-2 sm:grid-cols-3 xl:grid-cols-6">
        {workflow.map((label, index) => <li key={label} aria-current={active && !queued && phase?.group === index ? 'step' : undefined} className={`rounded-lg border px-3 py-2 text-xs ${active && !queued && phase?.group === index ? 'border-accent/50 bg-accent-muted font-semibold text-text-primary' : 'border-border-subtle text-text-muted'}`}><span className="mr-1.5 tabular-nums opacity-60">{index + 1}</span>{label}</li>)}
      </ol>
      {activity && (activity.statements || calls || hasChecks) && <div aria-label="Statement checks" className="rounded-xl border border-border-subtle bg-bg/70 p-4">
        {hasChecks && <div className="flex flex-wrap justify-between gap-2 text-xs"><span className="font-semibold text-text-primary">{recheck ?? (currentChecks ? 'Statement checks this pass' : 'Last statement checks')}</span><span className="tabular-nums text-text-secondary">{activity.checksCompleted} / {activity.checksTotal} checked</span></div>}
        {activity.statements && <p className="mt-3 text-sm leading-6 text-text-primary">{statementsLine(activity.statements)}</p>}
        {calls && <p className="mt-1 text-sm tabular-nums text-text-secondary">{calls}</p>}
        {hasChecks && <dl className="mt-3 grid grid-cols-2 gap-3 text-xs">
          {currentChecks && <div><dt className="text-text-muted">{recheck ? 'Still to re-check' : 'Still to check'}</dt><dd className="mt-1 text-lg tabular-nums text-text-primary">{remaining}</dd></div>}
          <div><dt className="text-text-muted">Saved checks reused</dt><dd className="mt-1 text-lg tabular-nums text-text-primary">{activity.checksReused}</dd></div>
        </dl>}
      </div>}
      {activity?.claims && <div className="rounded-xl border border-border-subtle bg-bg/70 p-4 text-xs leading-5">
        <h4 className="font-semibold text-text-primary">Statements</h4>
        <p className="mt-1 tabular-nums text-text-secondary">{jobTallyLine(activity.claims)}</p>
      </div>}
      <p className="flex flex-wrap items-center gap-2 text-xs leading-5 text-text-secondary"><Save size={14} className="shrink-0 text-accent" aria-hidden="true" /><span className="font-medium text-text-primary">{activity?.lastCheckpointAt ? `Checkpoint saved at ${new Date(activity.lastCheckpointAt).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}` : 'Progress saves automatically'}.</span>
        <span>{active ? 'Preparation can take hours; quitting pauses it, and it resumes from saved checkpoints when you reopen the app.' : paused ? 'Resume uses your current model settings and reuses valid saved checkpoints.' : 'Retry continues from valid saved checkpoints.'}</span></p>
      {activity && activity.recentSteps.length > 1 && <details className="rounded-xl border border-border-subtle px-4 py-3 text-xs">
        <summary className="cursor-pointer font-medium text-text-primary">Recent activity</summary>
        <ol className="mt-3 space-y-2 text-text-secondary">{[...activity.recentSteps].reverse().map((entry, index) => <li key={`${entry.startedAt}-${index}`} className="flex flex-wrap justify-between gap-2"><span>{PREPARATION_PHASES[entry.phase].title}</span><time className="tabular-nums text-text-muted" dateTime={new Date(entry.startedAt).toISOString()}>{new Date(entry.startedAt).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}</time></li>)}</ol>
      </details>}
    </div>}
    </>}
    {displayedFailedJobs.length > 0 && (
      <div className={showPrimary ? 'mt-2 border-t border-border-subtle pt-2' : ''}>
        {collapseFailedGroup ? (
          <>
            <div className="flex flex-wrap items-center justify-between gap-2 text-xs">
              <p role="status" className="flex min-w-0 flex-1 items-center gap-2 font-medium text-text-primary">
                <AlertCircle size={14} className="shrink-0 text-danger-fg" aria-hidden="true" />
                <span className="min-w-0 truncate">
                  {`${displayedFailedJobs.length} lessons failed preparation`}
                  {firstFailedTitle && (
                    <span className="font-normal text-text-secondary">
                      {` · ${firstFailedTitle} + ${displayedFailedJobs.length - 1} more`}
                    </span>
                  )}
                </span>
              </p>
              <div className="flex flex-wrap items-center gap-1.5">
                <button
                  type="button"
                  aria-expanded={failedListExpanded}
                  aria-controls={failedListId}
                  onClick={() => setFailedListExpanded((open) => !open)}
                  className="inline-flex h-7 items-center gap-1 rounded-lg border border-border-subtle bg-bg px-2.5 text-xs font-medium text-text-secondary transition-colors hover:border-border-default hover:text-text-primary"
                >
                  <span>{failedListExpanded ? 'Hide failed' : `Show ${displayedFailedJobs.length} failed`}</span>
                  <ChevronDown size={13} className={failedListExpanded ? 'rotate-180' : ''} aria-hidden="true" />
                </button>
                {!showPrimary && onManageQueue && (
                  <button
                    type="button"
                    onClick={onManageQueue}
                    className="h-7 rounded-lg border border-border-subtle bg-bg px-2.5 text-xs font-medium text-text-secondary transition-colors hover:border-border-default hover:text-text-primary"
                  >
                    Manage queue
                  </button>
                )}
                <button
                  type="button"
                  onClick={() => dismissJobs(displayedFailedJobs.map((item) => item.id))}
                  aria-label="Dismiss failed preparation notices"
                  title="Dismiss failed notices from lesson view"
                  className="inline-flex h-7 items-center gap-1 rounded-lg px-2 text-xs font-medium text-text-muted transition-colors hover:bg-surface-raised hover:text-text-primary"
                >
                  <X size={13} aria-hidden="true" />
                  <span>Dismiss failed</span>
                </button>
                {!showPrimary && minimizeButton && (
                  <>
                    <span aria-hidden="true" className="mx-0.5 h-3.5 w-px bg-border-subtle" />
                    {minimizeButton}
                  </>
                )}
              </div>
            </div>
            {failedListExpanded && (
              <div id={failedListId} className="mt-2.5 space-y-2 border-t border-border-subtle pt-2.5">
                {displayedFailedJobs.map((failedJob) => {
                  const failedTitle = failedJob.activity?.lessonTitle ?? lessonTitles?.[failedJob.lessonIds?.[0] ?? ''];
                  return (
                    <div key={failedJob.id} className="flex flex-wrap items-start justify-between gap-2 text-xs">
                      <div className="min-w-0 flex-1">
                        <p className="font-medium text-text-primary">
                          {`Lesson preparation failed${failedTitle ? ` · ${failedTitle}` : ''}`}
                        </p>
                        {failedJob.error
                          ? <PlainError error={jobErrorToError(failedJob)} className="mt-1 text-xs leading-5 text-danger-fg" />
                          : <p role="alert" className="mt-1 text-xs leading-5 text-danger-fg">Preparation stopped. Your draft and completed checkpoints remain saved.</p>}
                      </div>
                      <div className="flex items-center gap-1.5">
                        <button
                          type="button"
                          disabled={cancel.isPending || retry.isPending || Boolean(waitsForIndex)}
                          onClick={() => {
                            cancel.reset();
                            retry.reset();
                            retry.mutate(request(failedJob.id));
                          }}
                          className="h-7 rounded-lg border border-border-default bg-surface-raised/60 px-2.5 text-xs font-medium text-text-primary transition-colors hover:bg-surface-raised disabled:opacity-50"
                        >
                          {retry.isPending ? 'Retrying…' : 'Retry lesson preparation'}
                        </button>
                        <button
                          type="button"
                          onClick={() => dismissJobs([failedJob.id])}
                          aria-label={`Dismiss failed preparation${failedTitle ? ` for ${failedTitle}` : ''}`}
                          title="Dismiss from lesson view"
                          className="inline-flex h-7 w-7 items-center justify-center rounded-lg text-text-muted transition-colors hover:bg-surface-raised hover:text-text-primary"
                        >
                          <X size={13} aria-hidden="true" />
                        </button>
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </>
        ) : (
          displayedFailedJobs.map((failedJob) => {
            const failedTitle = failedJob.activity?.lessonTitle ?? lessonTitles?.[failedJob.lessonIds?.[0] ?? ''];
            return (
              <div key={failedJob.id} className="flex flex-wrap items-start justify-between gap-2 text-xs">
                <div className="min-w-0 flex-1">
                  <p role="status" className="font-medium text-text-primary">
                    {`Lesson preparation failed${failedTitle ? ` · ${failedTitle}` : ''}`}
                  </p>
                  {failedJob.error
                    ? <PlainError error={jobErrorToError(failedJob)} className="mt-1 text-xs leading-5 text-danger-fg" />
                    : <p role="alert" className="mt-1 text-xs leading-5 text-danger-fg">Preparation stopped. Your draft and completed checkpoints remain saved.</p>}
                </div>
                <div className="flex items-center gap-1.5">
                  {!showPrimary && onManageQueue && (
                    <button type="button" onClick={onManageQueue} className="h-7 rounded-lg border border-border-subtle bg-bg px-2.5 text-xs font-medium text-text-secondary transition-colors hover:border-border-default hover:text-text-primary">Manage queue</button>
                  )}
                  <button
                    type="button"
                    disabled={cancel.isPending || retry.isPending || Boolean(waitsForIndex)}
                    onClick={() => {
                      cancel.reset();
                      retry.reset();
                      retry.mutate(request(failedJob.id));
                    }}
                    className="h-7 rounded-lg border border-border-default bg-surface-raised/60 px-2.5 text-xs font-medium text-text-primary transition-colors hover:bg-surface-raised disabled:opacity-50"
                  >
                    {retry.isPending ? 'Retrying…' : 'Retry lesson preparation'}
                  </button>
                  <button
                    type="button"
                    onClick={() => dismissJobs([failedJob.id])}
                    aria-label={`Dismiss failed preparation${failedTitle ? ` for ${failedTitle}` : ''}`}
                    title="Dismiss from lesson view"
                    className="inline-flex h-7 items-center gap-1 rounded-lg px-2 text-xs font-medium text-text-muted transition-colors hover:bg-surface-raised hover:text-text-primary"
                  >
                    <X size={13} aria-hidden="true" />
                    <span>Dismiss</span>
                  </button>
                  {!showPrimary && minimizeButton && (
                    <>
                      <span aria-hidden="true" className="mx-0.5 h-3.5 w-px bg-border-subtle" />
                      {minimizeButton}
                    </>
                  )}
                </div>
              </div>
            );
          })
        )}
      </div>
    )}
  </section>;
}
