import { useMemo, useRef, useState } from 'react';

import { Clock3, Copy, History, Pause, Play, RotateCcw, Save, Sparkles, Trash2 } from 'lucide-react';

import { useDecideLearningRecallDuplicate, useLearningRecallV2, useReviewLearningRecallCard, useSaveLearningRecallCard } from '@/features/learning/portability/useLearningPortability';
import { useRetry } from '@/features/learning/practice/shared/useRetry';
import { CardText, cardPreview } from '@/features/learning/recall/CardText';
import { CardLifecycleDialogs, type CardTarget } from '@/features/learning/recall/flashcards/CardLifecycleDialogs';
import { useSetFlashcardSuspended } from '@/features/learning/recall/flashcards/useFlashcards';
import { SpacedRepetitionCurve } from '@/features/learning/recall/SpacedRepetitionCurve';
import { useLearningSourceWorkspace } from '@/features/learning/sources/useLearningSources';
import { newId } from '@/lib/api';
import type { LearningRecallCardDto, LearningRecallCardFormat, LearningRecallContentDto, StudyRating } from '@/lib/bindings';
import { Editable } from '@/shared/edits/Editable';
import { openEditor } from '@/shared/edits/editorStore';

const formats: { value: LearningRecallCardFormat; label: string; help: string }[] = [
  { value: 'multiple_choice', label: 'Multiple choice', help: 'Choose one answer from two or more distinct options.' },
  { value: 'question_answer', label: 'Question & answer', help: 'A direct prompt with a concise response.' },
  { value: 'cloze', label: 'Cloze', help: 'A sentence or code sample with a deliberate omission.' },
  { value: 'reverse', label: 'Reverse', help: 'Recall the concept or question from its explanation.' },
  { value: 'code_prediction', label: 'Code prediction', help: 'Predict the output or state change of a code fragment.' },
  { value: 'reconstruction', label: 'Reconstruction', help: 'Rebuild a sequence, process, or artifact from its parts.' },
];
const emptyContent = (): LearningRecallContentDto => ({ prompt: '', answer: '', explanation: '', options: [], correctOptionIndex: null, language: null, clozeDeletions: [] });
function formatName(format: LearningRecallCardFormat) { return formats.find((item) => item.value === format)?.label ?? format.replace(/_/g, ' '); }
function maskCloze(prompt: string, deletions: string[]) {
  return deletions.filter(Boolean).reduce((text, deletion) => text.split(deletion).join('＿＿＿＿'), prompt);
}

export function RecallEvolutionPanel({ programId, active }: { programId: string; active: boolean }) {
  const query = useLearningRecallV2(programId);
  const sourceQuery = useLearningSourceWorkspace(programId);
  const saveCard = useSaveLearningRecallCard(programId);
  const decideDuplicate = useDecideLearningRecallDuplicate(programId);
  const reviewCard = useReviewLearningRecallCard(programId);
  const toggleSuspended = useSetFlashcardSuspended();
  const [selectedId, setSelectedId] = useState('');
  const [editorOpen, setEditorOpen] = useState(false);
  const [resetTarget, setResetTarget] = useState<CardTarget | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<CardTarget | null>(null);
  const [format, setFormat] = useState<LearningRecallCardFormat>('question_answer');
  const [content, setContent] = useState<LearningRecallContentDto>(emptyContent);
  const [sourceIds, setSourceIds] = useState<string[]>([]);
  const [changeReason, setChangeReason] = useState('');
  const [revealedId, setRevealedId] = useState('');
  // What the learner wrote from memory before revealing each due card.
  const [attempts, setAttempts] = useState<Record<string, string>>({});
  const [selectedReviewOptions, setSelectedReviewOptions] = useState<Record<string, number>>({});
  const [resultMessage, setResultMessage] = useState('');
  const [lastAction, setLastAction] = useState<'save' | 'duplicate' | 'review' | null>(null);
  const retry = useRef<Record<string, { key: string; request: Record<string, unknown> }>>({});
  const data = query.data;
  const cards = data?.cards ?? [];
  const selectedCard = cards.find((card) => card.id === selectedId) ?? null;
  const keepingFormat = selectedCard?.format === format;
  const sourceOptions = useMemo(() => (sourceQuery.data?.sources ?? []).flatMap((source) => source.versions.map((version) => ({ id: version.id, title: version.title, number: version.versionNumber, sourceId: source.id, removed: Boolean(source.deletedAt) }))), [sourceQuery.data?.sources]);
  const activeCards = cards.filter((card) => !card.suspended);
  const dueCards = activeCards.filter((card) => card.scheduler.dueAt <= Date.now());
  const cardActionBusy = toggleSuspended.isPending;
  const authoredOptions = content.options.map((option) => option.trim()).filter(Boolean);
  const multipleChoiceReady = authoredOptions.length >= 2 && new Set(authoredOptions.map((option) => option.toLocaleLowerCase())).size === authoredOptions.length && content.correctOptionIndex != null && Boolean(content.options[content.correctOptionIndex]?.trim());

  const startNew = () => { setSelectedId(''); setFormat('question_answer'); setContent(emptyContent()); setSourceIds([]); setChangeReason(''); setEditorOpen(true); setLastAction(null); };
  const editCard = (card: LearningRecallCardDto) => { setSelectedId(card.id); setFormat(card.format); setContent({ ...card.content, options: [...card.content.options], clozeDeletions: [...card.content.clozeDeletions] }); setSourceIds([...card.sourceVersionIds]); setChangeReason(''); setEditorOpen(true); setLastAction(null); };
  const updateContent = (key: keyof LearningRecallContentDto, value: string) => setContent((current) => ({ ...current, [key]: value }));
  const changeFormat = (nextFormat: LearningRecallCardFormat) => {
    setFormat(nextFormat);
    setContent((current) => ({
      ...current,
      options: nextFormat === 'multiple_choice' ? current.options : [],
      correctOptionIndex: nextFormat === 'multiple_choice' ? current.correctOptionIndex : null,
      language: nextFormat === 'code_prediction' ? current.language : null,
      clozeDeletions: nextFormat === 'cloze' ? current.clozeDeletions : [],
    }));
  };
  const toggleSource = (versionId: string) => setSourceIds((current) => current.includes(versionId) ? current.filter((id) => id !== versionId) : [...current, versionId]);

  const saveRun = useRetry(async (request: Record<string, unknown>) => {
    await saveCard.mutateAsync(request as never);
    delete retry.current.save; setEditorOpen(false); setResultMessage('Card version saved.');
  });
  const duplicateRun = useRetry(async (request: Record<string, unknown>, accept: boolean) => {
    await decideDuplicate.mutateAsync(request as never);
    delete retry.current[`duplicate:${String(request.suggestionId)}`];
    setResultMessage(accept ? 'Duplicate suggestion confirmed.' : 'Duplicate suggestion dismissed.');
  });
  const reviewRun = useRetry(async (request: Record<string, unknown>, cardId: string) => {
    await reviewCard.mutateAsync(request as never);
    delete retry.current[`review:${cardId}`]; setRevealedId('');
    setAttempts((current) => { const next = { ...current }; delete next[cardId]; return next; });
    setSelectedReviewOptions((current) => { const next = { ...current }; delete next[cardId]; return next; });
    setResultMessage('Review saved to this card’s schedule.');
  });
  const failed = lastAction === 'save' ? saveRun : lastAction === 'duplicate' ? duplicateRun : lastAction === 'review' ? reviewRun : null;
  const error = failed?.error ?? '';

  const save = () => {
    let nextContent: LearningRecallContentDto;
    if (selectedCard?.format === format) {
      nextContent = selectedCard.content;
    } else {
      const optionEntries = format === 'multiple_choice' ? content.options.map((value, originalIndex) => ({ value: value.trim(), originalIndex })).filter((entry) => entry.value) : [];
      const options = optionEntries.map((entry) => entry.value);
      const correctOptionIndex = format === 'multiple_choice' && content.correctOptionIndex != null ? optionEntries.findIndex((entry) => entry.originalIndex === content.correctOptionIndex) : -1;
      nextContent = { ...content, prompt: content.prompt.trim(), answer: content.answer.trim(), explanation: content.explanation.trim(), options, correctOptionIndex: correctOptionIndex >= 0 ? correctOptionIndex : null, language: format === 'code_prediction' ? content.language?.trim() || null : null, clozeDeletions: format === 'cloze' ? content.clozeDeletions.map((value) => value.trim()).filter(Boolean) : [] };
    }
    const cardId = selectedCard?.id ?? retry.current.save?.request.cardId as string | undefined ?? newId();
    const payload = { programId, cardId, expectedContentRevision: selectedCard?.contentRevision ?? null, format, content: nextContent, sourceVersionIds: sourceIds, changeReason: changeReason.trim() || (selectedCard ? 'Learner revision' : 'Learner-authored card') };
    const key = JSON.stringify(payload);
    let entry = retry.current.save;
    if (entry?.key !== key) entry = { key, request: { ...payload, operationId: newId() } };
    retry.current.save = entry;
    setResultMessage(''); setLastAction('save');
    void saveRun.run(entry.request);
  };

  const decide = (suggestionId: string, accept: boolean) => {
    const payload = { programId, suggestionId, accept };
    const key = JSON.stringify(payload);
    let entry = retry.current[`duplicate:${suggestionId}`];
    if (entry?.key !== key) entry = { key, request: { ...payload, operationId: newId() } };
    retry.current[`duplicate:${suggestionId}`] = entry;
    setLastAction('duplicate');
    void duplicateRun.run(entry.request, accept);
  };

  const review = (card: LearningRecallCardDto, rating: StudyRating) => {
    const payload = { programId, cardId: card.id, expectedReviewCount: card.scheduler.reviewCount, rating, selectedOption: selectedReviewOptions[card.id] ?? null };
    const key = JSON.stringify(payload);
    let entry = retry.current[`review:${card.id}`];
    if (entry?.key !== key) entry = { key, request: { ...payload, reviewId: newId() } };
    retry.current[`review:${card.id}`] = entry;
    setResultMessage(''); setLastAction('review');
    void reviewRun.run(entry.request, card.id);
  };

  if (!active) return null;
  if (query.isLoading) return <div role="status" className="rounded-xl border border-border-subtle bg-surface p-6 text-sm text-text-muted shadow-sm">Loading versioned recall…</div>;
  if (query.error) return <section className="rounded-xl border border-border-subtle bg-surface p-6 shadow-sm"><h3 className="font-sans text-lg font-semibold tracking-tight text-text-primary">Versioned recall is unavailable</h3><p role="alert" className="mt-2 text-sm text-danger-fg">{query.error.message}</p><button type="button" onClick={() => void query.refetch()} className="mt-3 inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3.5 text-xs font-medium text-text-secondary shadow-control hover:border-border-strong hover:bg-surface-raised hover:text-text-primary">Retry</button></section>;

  return <div className="space-y-4" data-testid="learning-recall-evolution"><section className="rounded-xl border border-border-subtle bg-surface p-4 shadow-sm sm:p-5"><header className="flex flex-wrap items-start justify-between gap-3"><div><p className="text-xxs font-semibold uppercase tracking-[.14em] text-accent">Versioned recall library</p><h3 className="mt-0.5 font-sans text-lg font-semibold tracking-tight text-text-primary">Cards that can evolve</h3><p className="mt-1 max-w-2xl text-xs leading-5 text-text-secondary">Cards keep immutable content versions, source-version links, and a replayable schedule history.</p></div><div className="flex items-center gap-2"><span className="rounded-full bg-surface-sunken px-2.5 py-1 text-xxs tabular-nums text-text-muted">{cards.length} cards</span><span className="rounded-full bg-accent-muted px-2.5 py-1 text-xxs font-medium tabular-nums text-accent">{dueCards.length} due</span><button type="button" onClick={startNew} className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover"><Sparkles size={13} />Create a typed card</button></div></header>
    <p className="mt-3 border-t border-border-subtle pt-2.5 text-xxs leading-4 text-text-muted"><strong className="font-medium text-text-secondary">Scheduler disclosure:</strong> {data?.schedulerDisclosure || 'Cards are scheduled with FSRS 6 and its default parameters. A review interval is not a promise or measurement of retention.'} Personal parameters are not optimized here.</p>
    {error && <div role="alert" className="mt-4 flex flex-wrap items-center justify-between gap-2 rounded-lg border border-danger/30 bg-danger-muted p-3 text-xs text-danger-fg"><span>{error}</span>{failed?.conflict ? <button type="button" disabled={query.isFetching} onClick={() => { void query.refetch(); setLastAction(null); }} className="inline-flex items-center gap-1 font-medium underline"><RotateCcw size={12} aria-hidden="true" />Reload cards</button> : <button type="button" disabled={saveCard.isPending || decideDuplicate.isPending || reviewCard.isPending} onClick={failed?.retry} className="inline-flex items-center gap-1 font-medium underline"><RotateCcw size={12} aria-hidden="true" />Try again</button>}</div>}{resultMessage && <p role="status" className="mt-3 rounded-lg bg-success-muted p-3 text-xs text-success-fg">{resultMessage}</p>}
    {editorOpen && <section aria-labelledby="recall-card-editor-title" className="mt-4 border-t border-border-subtle pt-4"><div className="flex flex-wrap items-start justify-between gap-2"><div><p className="text-xxs font-semibold uppercase tracking-[.13em] text-accent">{selectedCard ? `Revision ${selectedCard.contentRevision + 1}` : 'New card'}</p><h4 id="recall-card-editor-title" className="font-sans text-base font-semibold tracking-tight text-text-primary">Write from a source version</h4></div><span className="rounded-full bg-surface-sunken px-2.5 py-0.5 text-xxs text-text-muted">Learner-authored</span></div>
      <label className="mt-3 block text-xs font-medium text-text-secondary">Card format<select value={format} onChange={(event) => changeFormat(event.target.value as LearningRecallCardFormat)} className="mt-1.5 block h-9 w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 text-xs text-text-primary shadow-control">{formats.map((item) => <option key={item.value} value={item.value}>{item.label}</option>)}</select></label><p className="mt-1 text-xxs leading-4 text-text-muted">{formats.find((item) => item.value === format)?.help}</p>
      {!keepingFormat && <><label className="mt-3 block text-xs font-medium text-text-secondary">Prompt<textarea aria-label="Card prompt" value={content.prompt} onChange={(event) => updateContent('prompt', event.target.value)} rows={3} className="mt-1 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-xs leading-5 text-text-primary shadow-control" /></label>{format !== 'multiple_choice' && <label className="mt-3 block text-xs font-medium text-text-secondary">Answer<textarea aria-label="Card answer" value={content.answer} onChange={(event) => updateContent('answer', event.target.value)} rows={2} className="mt-1 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-xs leading-5 text-text-primary shadow-control" /></label>}<label className="mt-3 block text-xs font-medium text-text-secondary">Explanation<textarea aria-label="Card explanation" value={content.explanation} onChange={(event) => updateContent('explanation', event.target.value)} rows={2} className="mt-1 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-xs leading-5 text-text-primary shadow-control" /></label>{format === 'multiple_choice' && <div className="mt-3 grid gap-3 sm:grid-cols-[minmax(0,1fr)_minmax(10rem,0.45fr)]"><label className="block text-xs font-medium text-text-secondary">Options · one per line<textarea aria-label="Card options" value={content.options.join('\n')} onChange={(event) => setContent((current) => ({ ...current, options: event.target.value.split('\n'), correctOptionIndex: null, answer: '' }))} rows={4} className="mt-1 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-xs text-text-primary shadow-control" /></label><label className="block text-xs font-medium text-text-secondary">Correct option<select aria-label="Correct option" value={content.correctOptionIndex ?? ''} onChange={(event) => setContent((current) => { const correctOptionIndex = event.target.value === '' ? null : Number(event.target.value); return { ...current, correctOptionIndex, answer: correctOptionIndex == null ? '' : current.options[correctOptionIndex]?.trim() ?? '' }; })} className="mt-1 block h-9 w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 text-xs text-text-primary shadow-control"><option value="">Choose…</option>{content.options.map((option, index) => option.trim() && <option key={`${index}:${option}`} value={index}>{index + 1}. {option.trim()}</option>)}</select></label></div>}{format === 'code_prediction' && <label className="mt-3 block text-xs font-medium text-text-secondary">Code language<input value={content.language ?? ''} onChange={(event) => updateContent('language', event.target.value)} className="mt-1 block h-9 w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 text-xs text-text-primary shadow-control" /></label>}{format === 'cloze' && <label className="mt-3 block text-xs font-medium text-text-secondary">Cloze deletions · one per line<textarea aria-label="Cloze deletions" value={content.clozeDeletions.join('\n')} onChange={(event) => setContent((current) => ({ ...current, clozeDeletions: event.target.value.split('\n') }))} rows={3} className="mt-1 block w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 py-2 text-xs text-text-primary shadow-control" /></label>}</>}
      <fieldset className="mt-4 rounded-lg border border-border-subtle bg-surface-sunken/40 p-3"><legend className="px-1 text-xs font-medium text-text-primary">Saved source versions</legend>{sourceOptions.length ? <div className="max-h-36 space-y-1 overflow-auto">{sourceOptions.map((option) => <label key={option.id} className="flex min-w-0 items-start gap-2 rounded px-2 py-1.5 text-xs hover:bg-surface"><input type="checkbox" checked={sourceIds.includes(option.id)} onChange={() => toggleSource(option.id)} className="mt-0.5 accent-accent" /><span className="min-w-0 wrap-break-word text-text-secondary">{option.title} · v{option.number}{option.removed ? ' · historical' : ''}</span></label>)}</div> : <p className="text-xs text-text-muted">Add saved source versions before linking evidence to this card.</p>}</fieldset>
      <label className="mt-3 block text-xs font-medium text-text-secondary">Why was this card changed?<input value={changeReason} onChange={(event) => setChangeReason(event.target.value)} placeholder="Optional reason for the version history" className="mt-1 block h-9 w-full min-w-0 rounded-lg border border-border-default bg-surface px-3 text-xs text-text-primary shadow-control" /></label>
      <div className="mt-4 flex flex-wrap gap-2"><button type="button" disabled={saveCard.isPending || (!keepingFormat && (!content.prompt.trim() || !content.answer.trim() || (format === 'multiple_choice' && !multipleChoiceReady)))} onClick={save} className="inline-flex h-8 items-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50"><Save size={13} />{saveCard.isPending ? 'Saving version…' : 'Save card version'}</button><button type="button" onClick={() => setEditorOpen(false)} className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-secondary shadow-control transition-colors hover:border-border-strong hover:bg-surface-raised hover:text-text-primary">Cancel</button></div>
    </section>}
    </section>

    {data?.duplicates.some((item) => item.status === 'pending') && <section className="rounded-xl border border-warning/25 bg-surface p-4 shadow-sm sm:p-5"><div className="flex items-center gap-2"><Copy size={15} className="text-warning-fg" /><h4 className="font-sans text-base font-semibold tracking-tight text-text-primary">Possible duplicate cards</h4></div><p className="mt-1 text-xs text-text-muted">Suggestions are a prompt to review wording, not a decision about learning value.</p><div className="mt-3 divide-y divide-border-subtle">{data.duplicates.filter((item) => item.status === 'pending').map((duplicate) => { const card = cards.find((item) => item.id === duplicate.cardId); const possible = cards.find((item) => item.id === duplicate.possibleDuplicateCardId); return <article key={duplicate.id} className="py-3 first:pt-0 last:pb-0"><div className="grid gap-2 sm:grid-cols-2"><div className="rounded-lg bg-surface-sunken/60 p-3"><span className="text-xxs font-medium uppercase tracking-wide text-text-muted">This card</span><p className="mt-1 text-xs text-text-primary">{card ? cardPreview(card.content.prompt) : duplicate.cardId}</p></div><div className="rounded-lg bg-surface-sunken/60 p-3"><span className="text-xxs font-medium uppercase tracking-wide text-text-muted">Possible match</span><p className="mt-1 text-xs text-text-primary">{possible ? cardPreview(possible.content.prompt) : duplicate.possibleDuplicateCardId}</p></div></div><p className="mt-2 text-xxs leading-4 text-text-muted">{duplicate.reason}{duplicate.similarity != null ? ` · similarity ${duplicate.similarity.toFixed(2)}` : ''}</p><div className="mt-2.5 flex gap-2"><button type="button" disabled={decideDuplicate.isPending} onClick={() => decide(duplicate.id, true)} className="inline-flex h-8 items-center rounded-lg bg-action px-3 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50">Mark as duplicate</button><button type="button" disabled={decideDuplicate.isPending} onClick={() => decide(duplicate.id, false)} className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-secondary shadow-control transition-colors hover:border-border-strong hover:bg-surface-raised hover:text-text-primary disabled:opacity-50">Keep both</button></div></article>; })}</div></section>}

    <section className="rounded-xl border border-border-subtle bg-surface p-4 shadow-sm sm:p-5"><div><p className="text-xxs font-semibold uppercase tracking-[.14em] text-text-muted">Schedules</p><h4 className="font-sans text-base font-semibold tracking-tight text-text-primary">Where each card stands</h4><p className="mt-1 text-xs leading-5 text-text-secondary">Every card is scheduled with FSRS 6. Its reviews stay in the review history.</p></div>
    <div className="mt-4">
      <SpacedRepetitionCurve
        cards={activeCards.map((card) => ({
          id: card.id,
          dueAt: card.scheduler.dueAt,
          intervalDays: card.scheduler.intervalDays,
          reviewCount: card.scheduler.reviewCount,
          stability: card.scheduler.stability,
        }))}
      />
    </div>
    {toggleSuspended.isError && <p role="alert" className="mt-3 text-xs text-danger-fg">{toggleSuspended.error.message}</p>}
    {cards.length > 0 ? <div className="mt-4 divide-y divide-border-subtle border-t border-border-subtle">{cards.map((card) => <div key={card.id} className="min-w-0 py-3 last:pb-0">
      <div className="flex flex-wrap items-start justify-between gap-2">
        <div className="min-w-0 flex-1">
          <Editable content={{ kind: 'study.card', key: card.id }} label={`card: ${card.content.prompt.split('\n')[0]}`}><p className={`truncate text-xs font-medium ${card.suspended ? 'text-text-muted line-through' : 'text-text-primary'}`}>{cardPreview(card.content.prompt)}</p></Editable>
          <p className="mt-1 text-xxs text-text-muted">
            {formatName(card.format)} · rev {card.contentRevision} · {card.scheduler.reviewCount} reviews
            {card.suspended
              ? <span className="ml-1.5 rounded-full bg-warning-muted px-2 py-0.5 font-medium text-warning-fg">Paused</span>
              : ` · due ${new Date(card.scheduler.dueAt).toLocaleDateString()}`}
          </p>
          {card.scheduler.stability != null && <p className="mt-0.5 text-xxs text-accent">FSRS 6 · stability {card.scheduler.stability.toFixed(1)} days</p>}
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <button type="button" onClick={() => editCard(card)} className="inline-flex items-center gap-1 text-xs font-medium text-accent hover:underline">Change format or sources</button>
          <button type="button" onClick={(event) => openEditor({ content: { kind: 'study.card', key: card.id }, path: null, fragment: null }, { returnFocusTo: event.currentTarget })} className="inline-flex items-center gap-1 text-xs font-medium text-accent hover:underline">Edit text</button>
          <button
            type="button"
            disabled={cardActionBusy}
            onClick={() => toggleSuspended.mutate({ cardId: card.id, suspended: !card.suspended })}
            className="inline-flex items-center gap-1 text-xs font-medium text-text-secondary hover:text-text-primary disabled:opacity-50"
          >
            {card.suspended ? <Play size={11} aria-hidden="true" /> : <Pause size={11} aria-hidden="true" />}
            {card.suspended ? 'Resume' : 'Pause'}
          </button>
          {card.scheduler.reviewCount > 0 && (
            <button
              type="button"
              disabled={cardActionBusy}
              onClick={() => setResetTarget({ id: card.id, prompt: card.content.prompt })}
              className="inline-flex items-center gap-1 text-xs font-medium text-text-secondary hover:text-text-primary disabled:opacity-50"
            >
              <RotateCcw size={11} aria-hidden="true" />
              Reset
            </button>
          )}
          <button
            type="button"
            disabled={cardActionBusy}
            onClick={() => setDeleteTarget({ id: card.id, prompt: card.content.prompt })}
            className="inline-flex items-center gap-1 text-xs font-medium text-danger-fg hover:underline disabled:opacity-50"
          >
            <Trash2 size={11} aria-hidden="true" />
            Delete
          </button>
        </div>
      </div>
    </div>)}</div> : <p className="mt-3 rounded-lg border border-dashed border-border-default p-4 text-xs text-text-muted">Typed card versions will appear here as you author them.</p>}</section>

    <section className="rounded-xl border border-border-subtle bg-surface p-4 shadow-sm sm:p-5"><div className="flex items-center gap-2"><Clock3 size={15} className="text-accent" /><h4 className="font-sans text-base font-semibold tracking-tight text-text-primary">Review and card history</h4><span className="ml-auto rounded-full bg-surface-sunken px-2.5 py-0.5 text-xxs text-text-muted">{dueCards.length} due</span></div>{dueCards.length ? <div className="mt-3 divide-y divide-border-subtle">{dueCards.map((card) => <article key={card.id} className="min-w-0 py-4 first:pt-1 last:pb-0"><div className="text-xxs font-semibold uppercase tracking-[.14em] text-text-muted">{formatName(card.format)} · due card</div>{card.format === 'code_prediction' ? <div className="mt-2 overflow-hidden rounded-lg border border-border-subtle bg-surface-sunken text-text-primary"><div className="border-b border-border-subtle px-3 py-1.5 text-xxs text-text-muted">{card.content.language || 'Code'}</div><pre className="overflow-x-auto whitespace-pre-wrap wrap-break-word p-3 font-mono text-xs leading-5">{card.content.prompt}</pre></div> : <div className="mt-2"><div className="text-xxs text-text-muted">{card.format === 'reverse' ? 'Recall the concept from its description' : card.format === 'reconstruction' ? 'Reconstruct the sequence or artifact' : card.format === 'cloze' ? `${card.content.clozeDeletions.length} omission${card.content.clozeDeletions.length === 1 ? '' : 's'}` : 'Recall prompt'}</div><CardText className="mt-1 font-serif text-base leading-6 text-text-primary" text={card.format === 'cloze' ? maskCloze(card.content.prompt, card.content.clozeDeletions) : card.content.prompt} /></div>}{card.format === 'multiple_choice' && revealedId !== card.id && <fieldset className="mt-3 space-y-2"><legend className="sr-only">Choose a recall answer</legend>{card.content.options.map((option, index) => <label key={`${card.id}:${index}`} className={`flex cursor-pointer items-start gap-2 rounded-lg border px-3 py-2 text-xs ${selectedReviewOptions[card.id] === index ? 'border-accent bg-accent-muted/45' : 'border-border-subtle bg-surface-sunken/40'}`}><input type="radio" name={`recall-${card.id}`} checked={selectedReviewOptions[card.id] === index} onChange={() => setSelectedReviewOptions((current) => ({ ...current, [card.id]: index }))} className="mt-0.5 accent-accent" /><span>{option}</span></label>)}</fieldset>}{revealedId !== card.id ? <>{card.format !== 'multiple_choice' && <label className="mt-3 block text-xs text-text-muted">Your answer · commit to one before you look<textarea value={attempts[card.id] ?? ''} onChange={(event) => setAttempts((current) => ({ ...current, [card.id]: event.target.value }))} rows={2} placeholder="Type what you remember…" className="mt-1 w-full resize-y rounded-lg border border-border-default bg-surface px-3 py-2 text-xs leading-5 text-text-primary shadow-control outline-hidden focus:border-accent" /></label>}<button type="button" onClick={() => setRevealedId(card.id)} className="mt-3 inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover">{(card.format === 'multiple_choice' ? selectedReviewOptions[card.id] != null : Boolean(attempts[card.id]?.trim())) ? 'Check my answer' : "I don't know yet: show me"}</button></> : <div className="mt-3 border-t border-border-subtle pt-3">{attempts[card.id]?.trim() && <div className="mb-2 rounded-lg bg-surface-sunken p-2.5"><div className="text-xxs font-semibold uppercase tracking-[.12em] text-text-muted">Your answer</div><p className="mt-1 whitespace-pre-wrap text-xs leading-5 text-text-secondary">{attempts[card.id].trim()}</p></div>}{card.format === 'multiple_choice' && card.content.correctOptionIndex != null && <p className={`mb-2 rounded-lg p-2 text-xs ${selectedReviewOptions[card.id] === card.content.correctOptionIndex ? 'bg-success-muted text-success-fg' : 'bg-warning-muted text-warning-fg'}`}>{selectedReviewOptions[card.id] === card.content.correctOptionIndex ? 'Your choice matches the saved answer.' : `Saved answer: ${card.content.options[card.content.correctOptionIndex]}`}</p>}<CardText className="text-sm font-medium text-text-primary" text={card.content.answer} />{card.format === 'cloze' && card.content.clozeDeletions.length > 0 && <p className="mt-2 text-xxs text-accent">Omissions: {card.content.clozeDeletions.join(' · ')}</p>}{card.content.explanation && <CardText className="mt-2 text-xs leading-5 text-text-secondary" text={card.content.explanation} />}<div className="mt-3 flex flex-wrap gap-2">{(['again', 'hard', 'good', 'easy'] as StudyRating[]).map((rating) => <button key={rating} type="button" disabled={reviewCard.isPending} onClick={() => review(card, rating)} className="inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium capitalize text-text-secondary shadow-control transition-colors hover:border-border-strong hover:bg-surface-raised hover:text-text-primary disabled:opacity-50">{reviewCard.isPending ? 'Saving…' : rating}</button>)}</div></div>}
        <details className="mt-3 pt-1"><summary className="flex cursor-pointer items-center gap-1.5 text-xs font-medium text-text-muted hover:text-text-secondary"><History size={12} />Content history · {card.versions.length} version{card.versions.length === 1 ? '' : 's'}</summary><ol className="mt-2 space-y-1.5 border-l border-border-subtle pl-3">{card.versions.slice().reverse().map((version) => <li key={`${card.id}:${version.revision}`} className="py-1"><div className="flex flex-wrap justify-between gap-1 text-xxs text-text-muted"><span>Revision {version.revision} · {formatName(version.format)}</span><time>{Number.isFinite(version.createdAt) ? new Date(version.createdAt).toLocaleString() : 'Time unavailable'}</time></div><p className="mt-0.5 text-xs text-text-secondary">{cardPreview(version.content.prompt)}</p><p className="mt-0.5 text-xxs text-text-muted">{version.changeReason} · {version.sourceVersionIds.length} source versions</p></li>)}</ol></details></article>)}</div> : <p className="mt-3 rounded-lg border border-dashed border-border-default p-4 text-xs text-text-muted">No cards are currently due according to their stored schedules.</p>}</section>

    <CardLifecycleDialogs
      resetTarget={resetTarget}
      deleteTarget={deleteTarget}
      onCloseReset={() => setResetTarget(null)}
      onCloseDelete={() => setDeleteTarget(null)}
      onResetComplete={() => setResultMessage('Card progress reset.')}
      onDeleteComplete={() => setResultMessage('Card deleted.')}
    />
  </div>;
}
