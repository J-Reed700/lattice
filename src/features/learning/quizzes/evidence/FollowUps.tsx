import { useState } from 'react';

import { TiptapViewer } from '@/components/TiptapEditor';
import { useAcceptFollowUp, useDismissFollowUp, useOperationIds } from '@/features/learning/quizzes/useQuizzes';
import type { LearningFollowUpActionKind, LearningFollowUpReasonCode, LearningFollowUpRecommendationDto, LearningOutcomeDefinitionDto } from '@/lib/bindings';

const reasonText: Record<LearningFollowUpReasonCode, string> = {
  missed_outcome: 'Missed outcome', assisted_success: 'Assisted success', low_transfer: 'Low transfer', stale_evidence: 'Stale evidence', uncertain_grade: 'Uncertain grade',
};
const actionText: Record<LearningFollowUpActionKind, string> = {
  lesson: 'Review the lesson', practice: 'Try practice', assessment: 'Take a quiz', recall: 'Recall review', practical: 'Apply it',
};
const pill = 'inline-flex h-8 items-center justify-center rounded-lg px-3 text-xs font-medium transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50';

/** Evidence-based next steps; accepting or dismissing one is idempotent and retryable. */
export function FollowUps({ programId, outcomes, followUps }: { programId: string; outcomes: LearningOutcomeDefinitionDto[]; followUps: LearningFollowUpRecommendationDto[] }) {
  const accept = useAcceptFollowUp();
  const dismiss = useDismissFollowUp();
  const operations = useOperationIds();
  const [failed, setFailed] = useState<{ item: LearningFollowUpRecommendationDto; kind: 'accept' | 'dismiss' } | null>(null);
  const pending = followUps.filter((item) => item.status === 'pending');
  const busyId = accept.isPending ? accept.variables?.followUpId : dismiss.isPending ? dismiss.variables?.followUpId : undefined;
  const decide = async (item: LearningFollowUpRecommendationDto, kind: 'accept' | 'dismiss') => {
    const key = `${kind}:${item.id}`;
    try {
      await (kind === 'accept' ? accept : dismiss).mutateAsync({ operationId: operations.take(key), programId, followUpId: item.id });
      operations.done(key);
      setFailed(null);
    } catch { setFailed({ item, kind }); }
  };
  return <section aria-labelledby="follow-ups-heading" className="rounded-xl border border-border-subtle bg-surface p-5 shadow-sm">
    <div className="flex flex-wrap items-end justify-between gap-2">
      <div><div className="text-xxs font-semibold uppercase tracking-[.15em] text-accent">Next steps</div>
        <h3 id="follow-ups-heading" className="mt-1 font-sans text-base font-semibold tracking-tight text-text-primary">From your evidence</h3></div>
      <span className="rounded-full bg-surface-sunken px-2.5 py-0.5 text-xxs font-medium text-text-muted">{pending.length} waiting</span>
    </div>
    {pending.length === 0 ? <p className="mt-4 rounded-lg bg-surface-sunken/60 px-3.5 py-3.5 text-xs leading-5 text-text-muted">Nothing to follow up yet. New results may suggest a next step.</p>
      : <ul className="mt-4 space-y-3">{pending.map((item) => <li key={item.id} className="rounded-lg border border-border-subtle bg-surface-sunken/40 p-3.5">
        <div className="flex flex-wrap items-center gap-2">
          <span className="rounded-full bg-accent-muted px-2.5 py-0.5 text-xxs font-semibold text-accent">{reasonText[item.reasonCode]}</span>
          {outcomes.find((outcome) => outcome.id === item.outcomeId) && <span className="text-xs text-text-muted">{outcomes.find((outcome) => outcome.id === item.outcomeId)?.title}</span>}
        </div>
        <div className="mt-2 text-sm leading-6 text-text-secondary"><TiptapViewer content={item.explanation} /></div>
        <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
          <span className="text-xs font-medium text-text-primary">Suggested: {actionText[item.actionKind]}</span>
          <div className="flex gap-1.5">
            <button type="button" disabled={Boolean(busyId)} onClick={() => void decide(item, 'dismiss')} className={`${pill} border border-border-default bg-surface text-text-secondary hover:border-border-strong hover:bg-surface-raised hover:text-text-primary`}>Dismiss</button>
            <button type="button" disabled={Boolean(busyId)} onClick={() => void decide(item, 'accept')} className={`${pill} bg-action text-action-fg shadow-action hover:bg-action-hover`}>{busyId === item.id ? 'Saving…' : 'Accept'}</button>
          </div>
        </div>
      </li>)}</ul>}
    {failed && <p role="alert" className="mt-3 flex flex-wrap items-center gap-2 text-xs text-danger-fg">That was not saved.
      <button type="button" onClick={() => void decide(failed.item, failed.kind)} className="inline-flex h-7 items-center rounded-md px-2 font-semibold underline hover:bg-danger-muted">Try again</button></p>}
  </section>;
}
