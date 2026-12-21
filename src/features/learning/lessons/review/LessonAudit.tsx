import { LoaderCircle } from 'lucide-react';

import { useAuditLessonNow, useLessonAudit, useProgramVerifierAudit } from '@/features/learning/lessons/review/useVerifierAudit';
import type { LearningLessonAuditDto, LearningLessonAuditResultDto } from '@/lib/bindings';

const tokens = (count: number) => count.toLocaleString();

/** "Auditing with <model> · batch 3 of 7 · 48,200 tokens sent" (§6.1, §14.4). */
export function auditLine(audit: LearningLessonAuditDto): string {
  const sent = `${tokens(audit.inputTokens)} tokens sent · ${tokens(audit.outputTokens)} received`;
  switch (audit.state) {
    case 'running': return `Auditing with ${audit.verifierModel} · ${audit.batchesPlanned ? `batch ${Math.min(audit.batchesDone + 1, audit.batchesPlanned)} of ${audit.batchesPlanned}` : 'planning batches'} · ${sent}`;
    case 'completed': return `Audit: ${audit.batchesDone} ${audit.batchesDone === 1 ? 'batch' : 'batches'} · ${sent} · ${audit.verifierModel}`;
    case 'stopped': return `Audit stopped after batch ${audit.batchesDone} of ${audit.batchesPlanned} · ${sent}`;
  }
}

/** The lesson's latest Verifier audit, if it has one. */
export function LessonAuditLine({ programId, lessonId }: { programId: string; lessonId: string }) {
  const audit = useLessonAudit(programId, lessonId).data;
  if (!audit) return null;
  return (
    <div className="mt-2 text-xs leading-5 text-text-muted">
      <p className="tabular-nums">{auditLine(audit)}</p>
      {audit.lastError && <p>Last error: {audit.lastError}</p>}
      {audit.webNote && <p>{audit.webNote}</p>}
    </div>
  );
}

function resultLine(result: LearningLessonAuditResultDto): string {
  if (result.disputes > 0) return `The Verifier disputes ${result.disputes} ${result.disputes === 1 ? 'statement' : 'statements'}; the lesson needs your review.`;
  if (result.outcome === 'deferred') return result.message ?? 'The audit is waiting to retry.';
  if (result.outcome === 'stopped') return [result.message, result.fix && `Fix: ${result.fix}`].filter(Boolean).join(' ') || 'The audit stopped.';
  return result.message ?? 'The Verifier agrees with every statement it checked.';
}

/** "Audit this lesson now" on a ready lesson of a course that opted in (§14.3). */
export function AuditLessonNow({ programId, lessonId }: { programId: string; lessonId: string }) {
  const optIn = useProgramVerifierAudit(programId).data;
  const run = useAuditLessonNow(programId, lessonId);
  const audit = useLessonAudit(programId, lessonId).data;
  if (!optIn?.on) return null;
  const hasDetails = Boolean(run.data || run.error || audit);
  return (
    <div className={hasDetails ? 'w-full rounded-xl border border-border-subtle bg-surface p-3 text-xs' : 'inline-flex flex-wrap items-center gap-2 text-xs'}>
      <div className="inline-flex flex-wrap items-center gap-2">
        <button
          type="button"
          disabled={run.isPending || Boolean(optIn.blocked)}
          onClick={() => run.mutate()}
          title={optIn.blocked ?? `Sends this lesson to ${optIn.destination ?? 'your Verifier'}; a dispute sends it back to Needs your review.`}
          className="inline-flex items-center gap-1.5 rounded-sm text-xs font-medium text-text-secondary underline-offset-2 transition-colors hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50"
        >
          {run.isPending && <LoaderCircle size={12} className="animate-spin motion-reduce:animate-none" aria-hidden="true" />}
          {run.isPending ? 'Auditing…' : 'Audit this lesson now'}
        </button>
        {optIn.blocked && <span className="text-text-muted">{optIn.blocked}</span>}
      </div>
      {run.data && (
        <div className="mt-2 flex w-full flex-wrap items-center justify-between gap-2">
          <p role="status" className="text-text-secondary">{resultLine(run.data)}</p>
          <button type="button" onClick={run.reset} className="shrink-0 font-medium text-text-muted underline hover:text-text-primary">
            Dismiss
          </button>
        </div>
      )}
      {run.error && (
        <div className="mt-2 flex w-full flex-wrap items-center justify-between gap-2 text-danger-fg">
          <p role="alert">{run.error.message}</p>
          <button type="button" onClick={run.reset} className="shrink-0 font-medium underline">
            Dismiss
          </button>
        </div>
      )}
      {audit && <div className="w-full"><LessonAuditLine programId={programId} lessonId={lessonId} /></div>}
    </div>
  );
}
