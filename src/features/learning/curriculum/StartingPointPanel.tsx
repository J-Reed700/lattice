import { useCallback, useEffect, useRef, useState } from 'react';

import { useLearningPlan, useSkipLearningDiagnostic, useStartLearningDiagnostic, useSubmitLearningDiagnostic } from '@/features/learning/curriculum/useLearningPlan';
import { useLearningProgram } from '@/features/learning/workspace/useLearningStudio';
import { MarkdownViewer } from '@/features/reading/components/viewers/MarkdownViewer';
import { isConflict } from '@/lib/api';
import type { SubmitLearningDiagnosticRequestDto } from '@/lib/bindings';
import { registerPendingSave } from '@/lib/pendingSaves';

interface DiagnosticSaveSession {
  diagnosticId: string;
  programId: string;
  expectedRevision: number | undefined;
  active: boolean;
  values: Record<string, string>;
  saved: string;
  revision: number;
  conflict: boolean;
  retry: SubmitLearningDiagnosticRequestDto | null;
  flight: Promise<boolean> | null;
}

export function StartingPointPanel({ programId, onStudy, onChallenge }: { programId: string; onStudy?: (lessonId: string) => void; onChallenge?: (lessonId: string) => void }) {
  const plan = useLearningPlan(programId);
  const program = useLearningProgram(programId);
  const start = useStartLearningDiagnostic();
  const submit = useSubmitLearningDiagnostic();
  const skip = useSkipLearningDiagnostic();
  const diagnostic = plan.data?.latestDiagnostic;
  const [answers, setAnswers] = useState<Record<string, string>>({});
  const [error, setError] = useState('');
  const [conflict, setConflict] = useState(false);
  const [saving, setSaving] = useState(false);
  const sessionRef = useRef<DiagnosticSaveSession | null>(null);
  const mountedRef = useRef(true);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const startId = useRef(crypto.randomUUID());
  const skipId = useRef(crypto.randomUUID());
  const finalRequest = useRef<SubmitLearningDiagnosticRequestDto | null>(null);
  const active = diagnostic?.status === 'active';
  const expectedRevision = program.data?.summary.revision;

  const currentSession = sessionRef.current;
  if (diagnostic && currentSession?.diagnosticId === diagnostic.id) {
    currentSession.active = active;
    currentSession.expectedRevision = expectedRevision;
  }

  const clearTimer = useCallback(() => {
    if (timerRef.current !== null) {
      clearTimeout(timerRef.current);
      timerRef.current = null;
    }
  }, []);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
    };
  }, []);

  const flushSession = useCallback(async (session: DiagnosticSaveSession | null): Promise<boolean> => {
    if (!session?.active || session.expectedRevision === undefined) return true;
    if (session.conflict) return false;
    if (session.flight) return session.flight;
    const isCurrent = () => mountedRef.current && sessionRef.current === session;
    const work = (async () => {
      if (isCurrent()) setSaving(true);
      try {
        while (session.retry !== null || JSON.stringify(session.values) !== session.saved) {
          const snapshot = { ...session.values };
          const request = session.retry ?? {
            operationId: crypto.randomUUID(), programId: session.programId, diagnosticId: session.diagnosticId, expectedRevision: session.expectedRevision!,
            expectedDiagnosticRevision: session.revision, saveOnly: true,
            responses: Object.entries(snapshot).map(([promptId, response]) => ({ promptId, response })),
          };
          session.retry = request;
          const result = await submit.mutateAsync(request);
          session.revision = result.revision ?? session.revision + 1;
          session.saved = JSON.stringify(Object.fromEntries(request.responses.map((r) => [r.promptId, r.response])));
          session.retry = null;
          if (isCurrent()) setError('');
        }
        return true;
      } catch (cause) {
        const message = cause instanceof Error ? cause.message : String(cause);
        session.conflict = isConflict(cause);
        if (isCurrent()) {
          setError(message);
          setConflict(session.conflict);
        }
        return false;
      } finally {
        if (isCurrent()) setSaving(false);
      }
    })();
    session.flight = work;
    try { return await work; } finally { if (session.flight === work) session.flight = null; }
  }, [submit]);

  const flushSessionRef = useRef(flushSession);
  flushSessionRef.current = flushSession;

  const flush = useCallback(() => {
    clearTimer();
    return flushSessionRef.current(sessionRef.current);
  }, [clearTimer]);

  const flushRef = useRef(flush);
  flushRef.current = flush;

  useEffect(() => {
    if (!diagnostic) {
      sessionRef.current = null;
      return;
    }
    if (sessionRef.current?.diagnosticId === diagnostic.id) return;
    const initial = Object.fromEntries(diagnostic.responses.map((r) => [r.promptId, r.response]));
    const next: DiagnosticSaveSession = {
      diagnosticId: diagnostic.id,
      programId,
      expectedRevision,
      active: diagnostic.status === 'active',
      values: initial,
      saved: JSON.stringify(initial),
      revision: diagnostic.revision ?? 0,
      conflict: false,
      retry: null,
      flight: null,
    };
    sessionRef.current = next;
    finalRequest.current = null;
    setAnswers(initial);
    setError('');
    setConflict(false);
  }, [diagnostic, expectedRevision, programId]);

  useEffect(
    () => () => {
      clearTimer();
      const leaving = sessionRef.current;
      if (
        leaving?.active &&
        !leaving.conflict &&
        leaving.expectedRevision !== undefined &&
        (leaving.retry !== null || JSON.stringify(leaving.values) !== leaving.saved)
      ) {
        void flushSessionRef.current(leaving);
      }
    },
    [diagnostic?.id, programId, clearTimer],
  );

  useEffect(() => registerPendingSave(() => flushRef.current()), [diagnostic?.id]);
  useEffect(() => {
    if (!active || error) return;
    clearTimer();
    timerRef.current = setTimeout(() => {
      timerRef.current = null;
      void flushRef.current();
    }, 700);
    return clearTimer;
  }, [answers, active, error, clearTimer]);

  const finish = async () => {
    const session = sessionRef.current;
    if (!diagnostic || !session || expectedRevision === undefined || !(await flush())) return;
    finalRequest.current ??= {
      operationId: crypto.randomUUID(), programId, diagnosticId: diagnostic.id, expectedRevision,
      expectedDiagnosticRevision: session.revision, saveOnly: false,
      responses: diagnostic.prompts.map((p) => ({ promptId: p.id, response: session.values[p.id] ?? '' })),
    };
    try { await submit.mutateAsync(finalRequest.current); finalRequest.current = null; setError(''); }
    catch (cause) {
      const message = cause instanceof Error ? cause.message : String(cause);
      session.conflict = isConflict(cause);
      setError(message);
      setConflict(session.conflict);
    }
  };
  const reload = async (keep: boolean) => {
    const [refreshed] = await Promise.all([plan.refetch(), program.refetch()]);
    const latest = refreshed.data?.latestDiagnostic;
    const session = sessionRef.current;
    if (!latest || !session || latest.id !== diagnostic?.id || session.diagnosticId !== latest.id) return;
    session.revision = latest.revision ?? 0;
    const persisted = Object.fromEntries(latest.responses.map((r) => [r.promptId, r.response]));
    session.saved = JSON.stringify(persisted);
    if (!keep) { session.values = persisted; setAnswers(persisted); }
    session.retry = null; session.conflict = false; finalRequest.current = null; setConflict(false); setError('');
  };

  if (plan.isLoading || program.isLoading) return <p role="status" className="rounded-xl border border-border-subtle bg-surface p-6 text-sm text-text-muted">Loading your starting point…</p>;
  if (plan.isError || program.isError || !program.data) return <div role="alert" className="rounded-xl border border-danger/25 bg-surface p-5 text-sm text-text-primary"><p>Could not load your course.</p><button type="button" onClick={() => { void plan.refetch(); void program.refetch(); }} className="mt-3 inline-flex h-8 items-center rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary transition-colors hover:border-border-strong hover:bg-surface-raised">Retry starting point</button></div>;
  const busy = start.isPending || skip.isPending || submit.isPending;
  return <section className="rounded-xl border border-border-subtle bg-surface p-5 sm:p-6" aria-label="Starting-point assessment">
    <p className="text-xxs font-semibold uppercase tracking-wider text-accent">Your starting point · optional</p><h3 className="mt-1.5 font-sans text-xl font-semibold tracking-tight text-text-primary">Begin at the right level</h3>
    <p className="mt-2 max-w-3xl text-sm leading-6 text-text-secondary">Try a few short tasks from across the course. Show your reasoning or say where you get stuck. You’ll get a suggested starting point and specific practice to work on.</p>
    {!diagnostic || diagnostic.status === 'skipped' ? <div className="mt-5 flex flex-wrap gap-2.5"><button type="button" disabled={busy} onClick={() => start.mutate({ operationId: startId.current, programId, expectedRevision: expectedRevision! })} className="inline-flex h-9 items-center rounded-lg bg-action px-4 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50">{start.isPending ? 'Preparing short tasks…' : 'Check my starting point'}</button>{!diagnostic && <button type="button" disabled={busy} onClick={() => skip.mutate({ operationId: skipId.current, programId, expectedRevision: expectedRevision! })} className="inline-flex h-9 items-center rounded-lg border border-border-default bg-surface px-4 text-xs font-medium text-text-secondary transition-colors hover:border-border-strong hover:bg-surface-raised hover:text-text-primary disabled:opacity-50">Start from the foundations</button>}</div> : active ? <>
      <div className="mt-5 space-y-4">{diagnostic.prompts.map((prompt, index) => <div key={prompt.id} className="rounded-xl border border-border-subtle bg-bg/50 p-4"><p className="mb-2 text-xs font-semibold text-accent">Task {index + 1} · {prompt.outcomeTitle}</p><div className="max-w-none text-sm text-text-primary"><MarkdownViewer content={prompt.prompt} /></div><label htmlFor={`placement-${prompt.id}`} className="mt-4 block text-xs font-medium text-text-primary">Your reasoning</label><textarea id={`placement-${prompt.id}`} rows={4} value={answers[prompt.id] ?? ''} disabled={busy && !saving} onChange={(event) => { const next = { ...(sessionRef.current?.values ?? answers), [prompt.id]: event.target.value }; if (sessionRef.current) sessionRef.current.values = next; setAnswers(next); finalRequest.current = null; }} className="mt-1.5 w-full rounded-lg border border-border-default bg-surface p-3 text-sm leading-6 text-text-primary outline-hidden focus:border-accent" /><button type="button" disabled={busy && !saving} onClick={() => { const next = { ...(sessionRef.current?.values ?? answers), [prompt.id]: 'I am not sure how to solve this yet.' }; if (sessionRef.current) sessionRef.current.values = next; setAnswers(next); finalRequest.current = null; }} className="mt-2 inline-flex h-7 items-center text-xs font-medium text-accent hover:underline">I’m not sure yet</button></div>)}</div>
      <div className="mt-5 flex flex-wrap items-center justify-between gap-3"><span role="status" className="text-xs text-text-muted">{saving ? 'Saving your answers…' : 'Answers save as you work.'}</span><button type="button" disabled={busy || diagnostic.prompts.some((p) => !answers[p.id]?.trim())} onClick={() => void finish()} className="inline-flex h-9 items-center rounded-lg bg-action px-4 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover disabled:opacity-50">{busy && !saving ? 'Reviewing your reasoning…' : 'Get my starting-point feedback'}</button></div>
    </> : <div className="mt-5 space-y-4"><p className="text-xs leading-5 text-text-muted">{diagnostic.interpretation}</p>{diagnostic.findings?.length ? diagnostic.findings.map((finding) => {
      const outcome = diagnostic.prompts.find((p) => p.id === finding.promptId);
      const module = plan.data?.acceptedRevision?.modules.find((m) => m.outcomeIds.includes(finding.outcomeId));
      const lessonId = module?.lessons[0]?.id;
      return <article key={finding.promptId} className="rounded-xl border border-border-subtle bg-bg/50 p-4"><p className="text-xs font-semibold text-accent">{finding.signal === 'needs_practice' ? 'Worth practicing' : finding.signal === 'ready_for_challenge' ? 'Try a challenge' : 'Need more evidence'}</p><h4 className="mt-1.5 font-sans text-sm font-semibold text-text-primary">{outcome?.outcomeTitle}</h4><p className="mt-1.5 text-sm leading-6 text-text-secondary">{finding.feedback}</p>{finding.evidenceQuote && <blockquote className="mt-3 border-l-2 border-accent/40 pl-3 text-sm italic text-text-muted">“{finding.evidenceQuote}”</blockquote>}{lessonId && onStudy && <button type="button" onClick={() => finding.signal === 'ready_for_challenge' && onChallenge ? onChallenge(lessonId) : onStudy(lessonId)} className="mt-3 inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action transition-colors hover:bg-action-hover">{finding.signal === 'ready_for_challenge' && onChallenge ? 'Try the module checkpoint' : 'Study this topic'}</button>}</article>;
    }) : <p className="text-sm text-text-secondary">This older diagnostic saved a self-inventory. Future starting-point checks use performance tasks.</p>}</div>}
    {(error || start.error || skip.error) && <div role="alert" className="mt-4 rounded-xl border border-danger/30 bg-danger-muted p-4 text-sm text-danger-fg"><p>{error || String(start.error ?? skip.error)}</p>{conflict ? <div className="mt-2 flex gap-4"><button type="button" onClick={() => void reload(false)} className="underline">Load saved answers</button><button type="button" onClick={() => void reload(true)} className="underline">Keep my answers and retry</button></div> : error && active && <button type="button" onClick={() => void (finalRequest.current ? finish() : flush())} className="mt-2 font-semibold underline">Retry with my saved answers</button>}</div>}
  </section>;
}
