import { useEffect, useId, useMemo, useRef, useState } from 'react';

import { ArrowLeft, LoaderCircle } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { useLearningPlan } from '@/features/learning/curriculum/useLearningPlan';
import { AcceptSourceDialog } from '@/features/learning/lessons/review/AcceptSourceDialog';
import { AddSourceSheet, type AddSourceTarget } from '@/features/learning/lessons/review/AddSourceSheet';
import { ClaimInFocus } from '@/features/learning/lessons/review/ClaimInFocus';
import { ClaimQueue, queueRowId } from '@/features/learning/lessons/review/ClaimQueue';
import { ALL_RESOLVED, NEEDS_NOTE_HINT, cannotHere, progressLine, tallyLine, teachingNotesWait, unverifiedReviewLine } from '@/features/learning/lessons/review/claimReviewCopy';
import { NOTHING_CHANGED, confirmNeedsNote, currentPreparationJobs, reviewHold, type ClaimGroup, type TakenOutSentence } from '@/features/learning/lessons/review/claimReviewPresentation';
import { LessonAuditLine } from '@/features/learning/lessons/review/LessonAudit';
import { RemovedStatements } from '@/features/learning/lessons/review/RemovedStatements';
import { AuditHold, FocusMessage, StopReason } from '@/features/learning/lessons/review/ReviewHolds';
import { ReviewSourceReader, type ReaderRequest } from '@/features/learning/lessons/review/ReviewSourceReader';
import { SelectionBar } from '@/features/learning/lessons/review/SelectionBar';
import { isTeachingWaiting, TeachingFindings, teachingNoteId } from '@/features/learning/lessons/review/TeachingFindings';
import { useClaimReviewSession } from '@/features/learning/lessons/review/useClaimReviewSession';
import { useResumeLearningLessonReview, useSettleTeachingFindings } from '@/features/learning/lessons/review/useLessonClaimReview';
import { useReviewDrop, type DroppedSource } from '@/features/learning/lessons/review/useReviewDrop';
import { useReviewSelection } from '@/features/learning/lessons/review/useReviewSelection';
import { EMPTY_LESSON_ATTACH_RUN, lessonAttachRunKey, useSourceRecheckStore } from '@/features/learning/sources/sourceRecheckStore';
import { useEvidenceWaitsForIndex } from '@/features/learning/sources/useCourseIndexStatus';
import { useKeyboardShortcuts } from '@/hooks/useKeyboardShortcuts';
import type { ClaimSupportDto, ContentAddress, TeachingFindingDto } from '@/lib/bindings';
import { openEditor, useEditorStore } from '@/shared/edits/editorStore';

const NARROW = '(max-width: 767px)';

function useNarrow(): boolean {
  const [narrow, setNarrow] = useState(() => typeof window !== 'undefined' && typeof window.matchMedia === 'function' && window.matchMedia(NARROW).matches);
  useEffect(() => {
    if (typeof window.matchMedia !== 'function') return;
    const media = window.matchMedia(NARROW);
    const update = () => setNarrow(media.matches);
    update();
    media.addEventListener?.('change', update);
    return () => media.removeEventListener?.('change', update);
  }, []);
  return narrow;
}

const ALL_KEYS: Array<[string, string]> = [
  ['A', 'Accept'], ['Shift A', 'Accept the source for all'], ['E', 'Edit the sentence'], ['R', 'Remove it'], ['S', 'Add a source'],
  ['J / ↓', 'Next statement'], ['K / ↑', 'Previous statement'], ['U', 'Undo'], ['Enter', 'Open a queue row'], ['Esc', 'Close a form, then the screen'],
];

/**
 * The review screen (§3): the lesson's waiting claims as a queue beside one
 * claim in focus, the honest tally, Resume when nothing is left, and the
 * keyboard throughout. Drops and pastes anywhere open Add a source.
 */
export function ClaimReviewScreen({ programId, lessonId, lessonTitle, courseRevision, onBack, focusClaimId = null }: {
  programId: string;
  lessonId: string;
  lessonTitle: string;
  /** The course revision, which Resume's job action checks. */
  courseRevision: number;
  /** Back to the course page's Lessons tab. */
  onBack: () => void;
  /** The claim to put in focus when the review loads. */
  focusClaimId?: string | null;
}) {
  const session = useClaimReviewSession(programId, lessonId, focusClaimId);
  const resume = useResumeLearningLessonReview(programId, lessonId);
  const plan = useLearningPlan(programId);
  const waitsForIndex = useEvidenceWaitsForIndex(programId);
  const narrow = useNarrow();
  const resumeHelp = useId();
  const rootRef = useRef<HTMLDivElement>(null);
  const statementRef = useRef<HTMLParagraphElement>(null);
  const settleNotes = useSettleTeachingFindings(programId, lessonId);
  const [sheet, setSheet] = useState<{ target: AddSourceTarget; initial: DroppedSource | null; /** The teaching note the sheet was opened from. */ findingKey?: string } | null>(null);
  const [trusting, setTrusting] = useState<{ support: ClaimSupportDto; sharing: number } | null>(null);
  const [reader, setReader] = useState<ReaderRequest | null>(null);
  const [legend, setLegend] = useState(false);
  const [narrowView, setNarrowView] = useState<'queue' | 'claim'>('queue');
  const attachKey = lessonAttachRunKey(programId, lessonId);
  const attachRun = useSourceRecheckStore((store) => store.attachRuns[attachKey] ?? EMPTY_LESSON_ATTACH_RUN);
  const clearAttachBanner = useSourceRecheckStore((store) => store.clearLessonAttachBanner);

  const { review, active, ordered, waiting, groups } = session;
  const published = review?.state === 'ready';
  const openAt = (address: ContentAddress) => openEditor(address, { returnFocusTo: document.activeElement as HTMLElement | null });
  const activeAddress = published ? active?.location.address ?? null : null;
  const editable = activeAddress?.content.kind === 'learning.section' ? activeAddress : null;
  const editableQuestion = activeAddress?.content.kind === 'learning.question' ? activeAddress : null;
  const noteQuestionEditor = (finding: TeachingFindingDto) =>
    published && finding.address?.content.kind === 'learning.question' ? () => openAt(finding.address!) : null;
  const noteEditor = (finding: TeachingFindingDto) =>
    published && finding.address?.content.kind === 'learning.section' ? () => openAt(finding.address!) : null;
  const takenOutEditor = (entry: TakenOutSentence) => {
    const claim = review?.claims.find((candidate) => candidate.claimId === entry.statements[0]?.claimId);
    if (!published || claim?.putBackUnit == null) return null;
    return () => openAt({ content: { kind: 'learning.section', key: `${lessonId}/${claim.putBackUnit}` }, path: '/body', fragment: null });
  };
  const selection = useReviewSelection(useMemo(() => ordered.map((claim) => claim.claimId), [ordered]));
  // A preparation attempt for this lesson is running: act now, Resume is not needed.
  const jobActive = currentPreparationJobs(plan.data?.jobs ?? []).some((job) =>
    (job.status === 'pending' || job.status === 'running') &&
    (Boolean(job.lessonIds?.includes(lessonId)) || job.activity?.lessonTitle === lessonTitle),
  );
  const teachingWaiting = review?.teachingFindings.filter(isTeachingWaiting).length ?? 0;
  const removedCount = session.removed.reduce((sum, entry) => sum + entry.statements.length, 0);
  const notVerified = review?.state === 'ready' ? review.claims.filter((claim) => claim.state.state === 'unverified').length : 0;

  // After an action, focus moves to the statement of the claim now in focus.
  useEffect(() => {
    if (session.focusTick > 0) requestAnimationFrame(() => statementRef.current?.focus());
  }, [session.focusTick]);

  const groupOf = (claimId: string) => groups.find((group) => group.claims.some((claim) => claim.claimId === claimId)) ?? null;
  const sharingOf = (support: ClaimSupportDto | null) => (support?.role === 'supports'
    ? waiting.filter((claim) => claim.support?.role === 'supports' && claim.support.source.sourceId === support.source.sourceId).length : 0);
  const claimTarget = (): AddSourceTarget | null => {
    if (!active) return null;
    const others = (groupOf(active.claimId)?.claims ?? []).filter((claim) => claim.claimId !== active.claimId && !session.settling.has(claim.claimId)).map((claim) => claim.claimId);
    return { level: 'claim', claimIds: [active.claimId], others };
  };
  const openSheet = (target: AddSourceTarget | null, initial: DroppedSource | null = null, findingKey?: string) => {
    if (session.acting) return;
    if (target && (target.level === 'lesson' || target.claimIds.length)) {
      setSheet({ target, initial, ...(findingKey ? { findingKey } : {}) });
    }
  };
  const openNoteSheet = (claimId: string, findingKey: string) =>
    openSheet({ level: 'claim', claimIds: [claimId] }, null, findingKey);
  const openGroupSheet = (group: ClaimGroup) => openSheet({ level: group.key === 'queue' ? 'queue' : 'group', claimIds: group.claims.map((claim) => claim.claimId) }, null);
  const acceptSource = (support: ClaimSupportDto | null) => { if (support?.role === 'supports') setTrusting({ support, sharing: sharingOf(support) }); };

  const drop = useReviewDrop(rootRef, (source) => {
    if (sheet && (attachRun.isPending || attachRun.backendPending)) {
      session.say('Finishing the previous source check…');
      return;
    }
    const fallbackTarget = ordered.length
      ? { level: 'queue' as const, claimIds: ordered.map((claim) => claim.claimId) }
      : review
        ? { level: 'lesson' as const, claimIds: [] }
        : null;
    openSheet(sheet?.target ?? claimTarget() ?? fallbackTarget, source);
  });

  const editorOpen = useEditorStore((state) => state.current !== null);
  const anyOpen = Boolean(session.form || sheet || trusting || reader || editorOpen);
  const click = (keys: string) => rootRef.current?.querySelector<HTMLButtonElement>(`[aria-keyshortcuts="${keys}"]:not(:disabled)`)?.click();
  const shortcuts = useMemo(() => [
    { id: 'review-next', keys: 'J', description: 'Next statement', handler: () => session.step(1) },
    { id: 'review-next-arrow', keys: 'ArrowDown', description: 'Next statement', handler: () => session.step(1) },
    { id: 'review-previous', keys: 'K', description: 'Previous statement', handler: () => session.step(-1) },
    { id: 'review-previous-arrow', keys: 'ArrowUp', description: 'Previous statement', handler: () => session.step(-1) },
    { id: 'review-accept', keys: 'A', description: 'Accept', handler: () => click('A') },
    { id: 'review-accept-source', keys: 'Shift+A', description: 'Accept the source for all', handler: () => click('Shift+A') },
    { id: 'review-edit', keys: 'E', description: 'Edit the sentence', handler: () => click('E') },
    { id: 'review-remove', keys: 'R', description: 'Remove it', handler: () => click('R') },
    { id: 'review-add-source', keys: 'S', description: 'Add a source', handler: () => click('S') },
    { id: 'review-undo', keys: 'U', description: 'Undo', handler: () => void session.undoLast() },
    { id: 'review-legend', keys: 'Shift+?', description: 'Keyboard keys', handler: () => setLegend((open) => !open) },
  ], [session]);
  useKeyboardShortcuts(shortcuts, { context: 'review', enabled: !anyOpen && !session.acting });
  const escape = useMemo(() => [{ id: 'review-escape', keys: 'Escape', description: 'Close a form, then the screen', global: Boolean(sheet) && !session.form, handler: () => {
    if (reader || trusting || editorOpen || useEditorStore.getState().current !== null) return; // the dialog closes itself
    if (session.form) session.setForm(null);
    else if (sheet) setSheet(null);
    else if (legend) setLegend(false);
    else if (narrow && narrowView === 'claim') setNarrowView('queue');
    else onBack();
  } }], [reader, trusting, editorOpen, session, sheet, legend, narrow, narrowView, onBack]);
  useKeyboardShortcuts(escape, { context: 'review', enabled: !editorOpen && !reader && !trusting });

  const header = (
    <header className="border-b border-border-subtle bg-surface px-4 py-3 sm:px-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <button type="button" onClick={onBack} className="inline-flex min-h-8 min-w-0 items-center gap-2 text-left font-sans text-base font-semibold tracking-tight text-text-primary transition-colors hover:text-accent">
          <ArrowLeft size={16} aria-hidden="true" className="shrink-0" /><span className="truncate">{lessonTitle}</span>
        </button>
        {review && <div className="flex flex-wrap items-center justify-end gap-3">
          <Button type="button" variant="outline" disabled={session.acting || Boolean(sheet) || attachRun.isPending || attachRun.backendPending} onClick={() => openSheet({ level: 'lesson', claimIds: [] })}>Add a source to the lesson</Button>
          {(review.state === 'needs_review' || review.state === 'stopped') && (() => {
          const hold = reviewHold(review, waiting.length);
          const blocked = jobActive ? 'Verification is running; it takes your changes into account at its next step.'
            : review.state === 'needs_review' && hold === 'claims' && !review.changedSinceStop ? NOTHING_CHANGED
            : waitsForIndex ?? null;
          const label = review.state === 'stopped' ? `Retry after fixing: ${review.stopReason?.fix ?? 'the cause above'}` : 'Resume verification';
          return <div className="flex flex-wrap items-center gap-2">
            {blocked && <p id={resumeHelp} className="max-w-xs text-xs text-text-secondary">{blocked}</p>}
            <Button type="button" size="lg" disabled={Boolean(blocked) || resume.isPending} aria-describedby={blocked ? resumeHelp : undefined}
              onClick={() => { resume.reset(); resume.mutate({ courseRevision }, { onSuccess: onBack }); }}>
              {resume.isPending && <LoaderCircle className="animate-spin motion-reduce:animate-none" aria-hidden="true" />}
              {resume.isPending ? 'Resuming…' : label}
            </Button>
          </div>;
        })()}
        </div>}
      </div>
      {review && <p data-testid="review-tally" className="mt-1 text-sm text-text-secondary">
        {jobActive && <span className="font-medium text-text-primary">Checking your changes · </span>}
        {tallyLine(review.counts, teachingWaiting) || 'Nothing to check yet'}
      </p>}
      {notVerified > 0 && <p className="mt-1 text-sm text-text-secondary">{unverifiedReviewLine(notVerified)}</p>}
      {review?.state === 'needs_review' && waiting.length === 0 && !review.changedSinceStop && <LessonAuditLine programId={programId} lessonId={lessonId} />}
      {resume.error && <p role="alert" className="mt-1 text-xs text-danger-fg">{resume.error.message}</p>}
    </header>
  );

  if (session.query.isPending) {
    return <div className="flex h-full min-h-0 flex-col bg-bg">{header}
      <div role="status" aria-label="Loading the review" className="grid flex-1 gap-4 p-4 md:grid-cols-[20rem_1fr] sm:p-6">
        <div className="h-64 animate-pulse rounded-xl border border-border-subtle bg-surface" /><div className="h-96 animate-pulse rounded-xl border border-border-subtle bg-surface" />
      </div></div>;
  }
  if (session.query.isError) {
    return <div className="flex h-full min-h-0 flex-col bg-bg">{header}
      <div role="alert" className="m-4 rounded-xl border border-danger/25 bg-danger-muted p-4 text-sm text-danger-fg sm:m-6">
        <p>{session.query.error.message}</p>
        <Button type="button" variant="outline" size="sm" className="mt-3" onClick={() => void session.query.refetch()}>Load again</Button>
      </div></div>;
  }

  const hold = review ? reviewHold(review, waiting.length) : 'claims';
  const auditStop = review?.stopReason?.audit ? review.stopReason : null;
  const position = session.activeIndex >= 0 ? session.activeIndex + 1 : 0;
  const settleNote = (findingKey: string) => settleNotes.mutateAsync({ findingKeys: [findingKey], settle: 'source_added' })
    .then(() => session.say('Source added. The note is resolved.'))
    .catch((error: unknown) => session.say(error instanceof Error ? error.message : 'The note could not be resolved.'));
  const sheetNode = sheet && review && (!sheet.findingKey || session.teachingActive) && <AddSourceSheet key={sheet.target.claimIds.join(',')} programId={programId} lessonId={lessonId} revision={review.revision}
    target={sheet.target} initial={sheet.initial} remaining={waiting.length - 1} onClose={() => setSheet(null)}
    onAdded={(report, summary, scope) => {
      const findingKey = sheet.findingKey;
      setSheet(null);
      if (!findingKey) { session.added(report, summary, scope); return; }
      requestAnimationFrame(() => document.getElementById(teachingNoteId(findingKey))?.focus());
      if (summary.stated) void settleNote(findingKey); else session.say(summary.line);
    }} />;

  // A source for the whole lesson opens above both columns, whatever the focus shows.
  const lessonSheet = sheet?.target.level === 'lesson' ? sheetNode : null;
  const focusSheet = lessonSheet ? null : sheetNode;

  const focus = (() => {
    if (!review) return <FocusMessage title="Not checked yet"><p>This lesson’s statements have not been checked yet. They appear here once preparation checks them.</p></FocusMessage>;
    if (review.state === 'stopped' && review.stopReason) return <FocusMessage title="Lesson preparation stopped"><StopReason reason={review.stopReason} /></FocusMessage>;
    if (session.removedActive && focusSheet) return focusSheet;
    if (session.removedActive) return <RemovedStatements sentences={session.removed} rewritten={session.rewritten} sections={review.sections}
      busy={session.acting} error={session.error} editSection={takenOutEditor}
      onPutBack={(claimIds, text, section) => void session.restore(claimIds, { action: 'put_back', text, section }, 'put_back')}
      onRestore={(claimId) => void session.restore([claimId], { action: 'restore_original' }, 'restore_original')}
      onAddSource={(claimId) => openSheet({ level: 'claim', claimIds: [claimId], others: [] })} />;
    if (session.teachingActive) return focusSheet || <TeachingFindings programId={programId} lessonId={lessonId} findings={review.teachingFindings}
      published={review.state === 'ready'} revision={review.revision} onAddSource={openNoteSheet} editSection={noteEditor} editQuestion={noteQuestionEditor} />;
    if (active) return <ClaimInFocus ref={statementRef} programId={programId} item={active} position={position || 1} total={Math.max(ordered.length, 1)}
      onPrevious={session.activeIndex > 0 ? () => session.step(-1) : null} onNext={session.activeIndex >= 0 && session.activeIndex < ordered.length - 1 ? () => session.step(1) : null}
      sharing={sharingOf(active.support)} busy={session.acting} error={session.error} form={session.form} onFormChange={session.setForm}
      onAct={(request, kind) => session.run(active, request, kind)} onAcceptSource={() => acceptSource(active.support)} onAddSource={() => openSheet(claimTarget())}
      closest={session.closestSupport} onOpenSource={(support) => setReader({ source: support.source, passage: support.passage, quote: support.quote })}
      onOpenRelevant={(source) => setReader({ source, passage: null, quote: null })} sheet={focusSheet}
      back={narrow ? <Button type="button" size="icon" variant="ghost" aria-label="Back to the queue" onClick={() => setNarrowView('queue')}><ArrowLeft aria-hidden="true" /></Button> : undefined}
      stickyActions={narrow} published={review.state === 'ready'} onEditSection={editable ? () => openAt(editable) : null}
      onEditQuestion={editableQuestion ? () => openAt(editableQuestion) : null} />;
    if (review.state === 'needs_review' && (hold === 'audit' || hold === 'audit_stop')) return <AuditHold reason={auditStop} />;
    if (focusSheet) return focusSheet;
    const takenOut = removedCount > 0
      ? <p>{removedCount === 1 ? '1 statement was taken out of the lesson. It is' : `${removedCount} statements were taken out of the lesson. They are`} listed under Taken out of the lesson.</p> : null;
    if (teachingWaiting > 0) return <FocusMessage title={teachingNotesWait(teachingWaiting)}>
      <p>Every statement is verified, confirmed by you, removed or edited.</p>
      {takenOut}
      <Button type="button" variant="outline" className="mt-3" onClick={() => { session.openTeaching(); if (narrow) setNarrowView('claim'); }}>Open the teaching notes</Button>
    </FocusMessage>;
    return <FocusMessage title="Everything is resolved">
      <p>{review.state === 'ready' ? 'Every statement is verified, confirmed by you, removed or edited.' : `Every statement is verified, confirmed by you, removed or edited. ${ALL_RESOLVED.replace('Everything is resolved. ', '')}`}</p>
      {takenOut}
    </FocusMessage>;
  })();

  const queue = <ClaimQueue groups={groups} mode={session.mode} onModeChange={session.setMode} activeId={active?.claimId ?? null}
    openedIds={session.opened} settledIds={session.settling}
    onSelect={(claimId) => { session.select(claimId); if (narrow) setNarrowView('claim'); requestAnimationFrame(() => document.getElementById(queueRowId(claimId))?.focus()); }}
    onAcceptSource={(group) => acceptSource(group.claims[0]?.support ?? null)} onAddSource={openGroupSheet}
    resolved={session.resolved}
    teachingWaiting={teachingWaiting} teachingActive={session.teachingActive} onOpenTeaching={() => { session.openTeaching(); if (narrow) setNarrowView('claim'); }}
    removedCount={removedCount} rewrittenCount={session.rewritten.length} removedActive={session.removedActive}
    onOpenRemoved={() => { session.openRemoved(); if (narrow) setNarrowView('claim'); }} busy={session.acting} selection={selection} />;
  const chosen = ordered.filter((claim) => selection.isSelected(claim.claimId));
  const runBatch = async (kind: 'confirm' | 'remove') => { if (await session.runMany(chosen, kind)) selection.clear(); };
  const hintOf = (verb: 'accepted' | 'removed', action: 'confirm' | 'remove') => (chosen.some((claim) => !claim.availableActions.includes(action)) ? cannotHere(verb) : undefined);
  const needsNote = chosen.some(confirmNeedsNote);
  const acceptHint = hintOf('accepted', 'confirm') ?? (needsNote ? NEEDS_NOTE_HINT : undefined);
  const removeHint = hintOf('removed', 'remove');
  const selectionBar = <SelectionBar count={chosen.length} noun={['statement', 'statements']} busy={session.acting} onClear={selection.clear}
    actions={[
      { label: 'Accept', onClick: () => void runBatch('confirm'), disabled: Boolean(acceptHint), hint: acceptHint },
      { label: 'Remove', onClick: () => void runBatch('remove'), disabled: Boolean(removeHint), hint: removeHint, tone: 'danger' },
    ]} />;
  const queueWithBar = <>{queue}{selectionBar}</>;

  return (
    <div ref={rootRef} {...drop.handlers} className={`relative flex h-full min-h-0 flex-col bg-bg ${drop.dragging ? 'ring-2 ring-inset ring-accent' : ''}`}>
      {header}
      {/* Always in the tree, so the first announcement is not lost. */}
      <div role="status" className={session.message ? 'flex flex-wrap items-center gap-3 border-b border-border-subtle bg-surface px-4 py-2 text-sm text-text-secondary sm:px-6' : 'sr-only'}>
        <p>{session.message}</p>
        {session.undo && <Button type="button" size="sm" variant="outline" disabled={session.acting} onClick={() => void session.undoLast()} aria-keyshortcuts="U">Undo</Button>}
      </div>
      {drop.importing && <p role="status" className="px-4 py-2 text-xs text-text-secondary sm:px-6">Importing {drop.importing}…</p>}
      {drop.error && <p role="alert" className="px-4 py-2 text-xs text-danger-fg sm:px-6">{drop.error}</p>}
      {!sheet && (attachRun.isPending || attachRun.backendPending) && (
        <p role="status" className="flex items-center gap-2 border-b border-border-subtle bg-surface px-4 py-2 text-xs text-text-secondary sm:px-6">
          <LoaderCircle size={13} className="shrink-0 animate-spin motion-reduce:animate-none" aria-hidden="true" />
          <span>{attachRun.progress ? progressLine(attachRun.progress) : attachRun.isPending ? 'Checking your source…' : 'Finishing the previous source check…'}</span>
        </p>
      )}
      {!sheet && !attachRun.isPending && attachRun.completedBanner && (
        <div role="status" className="flex flex-wrap items-center justify-between gap-2 border-b border-border-subtle bg-surface px-4 py-2 text-sm text-text-primary sm:px-6">
          <span>{attachRun.completedBanner}</span>
          <button type="button" onClick={() => clearAttachBanner(programId, lessonId)} className="text-xs font-medium text-text-muted underline">Dismiss</button>
        </div>
      )}
      {!sheet && !attachRun.isPending && !attachRun.backendPending && attachRun.error && (
        <div role="alert" className="flex flex-wrap items-center justify-between gap-2 border-b border-border-subtle bg-danger-muted px-4 py-2 text-xs text-danger-fg sm:px-6">
          <span>{attachRun.error}</span>
          <button type="button" onClick={() => clearAttachBanner(programId, lessonId)} className="font-medium underline">Dismiss</button>
        </div>
      )}
      {legend && <section aria-label="Keyboard keys" className="border-b border-border-subtle bg-surface px-4 py-3 sm:px-6">
        <ul className="grid gap-1 text-xs text-text-secondary sm:grid-cols-2 lg:grid-cols-3">
          {ALL_KEYS.map(([key, what]) => <li key={key}><kbd className="kbd">{key}</kbd> {what}</li>)}
        </ul>
        <p className="mt-2 text-xs text-text-muted">Keys do nothing while you type in a field.</p>
      </section>}

      {lessonSheet && <div className="max-h-[60vh] shrink-0 overflow-y-auto border-b border-border-subtle px-4 py-3 sm:px-6">{lessonSheet}</div>}

      {narrow ? (
        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
          {narrowView === 'queue' ? queueWithBar : <div className="rounded-xl border border-border-subtle bg-surface p-4 shadow-sm">{focus}</div>}
        </div>
      ) : (
        <div className="grid min-h-0 flex-1 grid-cols-[minmax(15rem,20rem)_minmax(0,1fr)] gap-4 p-4 lg:grid-cols-[minmax(17rem,22rem)_minmax(0,1fr)] sm:p-6">
          <div className="flex min-h-0 flex-col rounded-xl border border-border-subtle bg-surface-sunken/70 p-2">{queueWithBar}</div>
          <div className="min-h-0 overflow-y-auto rounded-xl border border-border-subtle bg-surface p-5 shadow-sm sm:p-6">{focus}</div>
        </div>
      )}

      <AcceptSourceDialog programId={programId} support={trusting?.support ?? null} sharing={trusting?.sharing ?? 0}
        onClose={() => setTrusting(null)} onTrusted={(result, support) => { setTrusting(null); session.trusted(result, support); }} />
      <ReviewSourceReader programId={programId} request={reader} onClose={() => setReader(null)} />
    </div>
  );
}
