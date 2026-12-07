import { AlertTriangle, CheckCircle2, Compass, Sparkles } from 'lucide-react';

import { PlainError } from '@/components/PlainError';
import type { CritiqueCardState } from '@/features/learning/lessons/active/useLessonCritique';
import { MarkdownViewer } from '@/features/reading/components/viewers/MarkdownViewer';
import type { LessonCritiqueVerdict } from '@/lib/bindings';

const VERDICT_META: Record<LessonCritiqueVerdict, {
  label: string;
  badgeClass: string;
  Icon: typeof CheckCircle2;
}> = {
  solid: {
    label: 'Solid reasoning',
    badgeClass: 'border-success/30 bg-success-muted text-success-fg',
    Icon: CheckCircle2,
  },
  partial: {
    label: 'On the right track — partial',
    badgeClass: 'border-warning/30 bg-warning-muted text-warning-fg',
    Icon: Compass,
  },
  misconception: {
    label: 'Key misconception spotted',
    badgeClass: 'border-danger/30 bg-danger-muted text-danger-fg',
    Icon: AlertTriangle,
  },
};

function VerdictBadge({ verdict }: { verdict: LessonCritiqueVerdict }) {
  const { label, badgeClass, Icon } = VERDICT_META[verdict];
  return (
    <span className={`inline-flex items-center gap-1.5 rounded-full border px-2.5 py-0.5 text-xs font-medium ${badgeClass}`}>
      <Icon size={12} aria-hidden="true" />
      {label}
    </span>
  );
}

function CritiqueList({ heading, items }: { heading: string; items: string[] }) {
  return (
    <div className="rounded-md bg-surface-sunken/50 p-2.5">
      <p className="text-[11px] font-semibold uppercase tracking-wide text-text-secondary">{heading}</p>
      <ul className="mt-1.5 list-disc space-y-1 pl-4 text-xs leading-5 text-text-primary">
        {items.map((item, index) => (
          <li key={`${index}-${item}`}>
            <MarkdownViewer content={item} />
          </li>
        ))}
      </ul>
    </div>
  );
}

export function LessonCritiqueCard({ critique, isPending, checking, error }: CritiqueCardState) {
  if (!isPending && !error && !critique) {
    return null;
  }

  return (
    <div className="mt-3 rounded-lg border border-border-subtle bg-surface p-3.5 text-sm shadow-2xs">
      {isPending && (
        <p className="flex items-center gap-2 text-xs text-text-secondary">
          <Sparkles size={14} className="animate-pulse text-accent" aria-hidden="true" />
          {checking}
        </p>
      )}
      {error && <PlainError error={error} className="text-xs text-danger-fg" />}
      {critique && !isPending && (
        <div className="space-y-3">
          <div className="flex flex-wrap items-center gap-2">
            <VerdictBadge verdict={critique.verdict} />
          </div>
          <div className="studio-lesson-prose mt-0! text-sm leading-6 text-text-primary">
            <MarkdownViewer content={critique.summary} />
          </div>
          {(critique.strengths.length > 0 || critique.gaps.length > 0) && (
            <div className={`grid gap-3 ${critique.strengths.length > 0 && critique.gaps.length > 0 ? 'sm:grid-cols-2' : ''}`}>
              {critique.strengths.length > 0 && <CritiqueList heading="What you nailed" items={critique.strengths} />}
              {critique.gaps.length > 0 && <CritiqueList heading="What to sharpen" items={critique.gaps} />}
            </div>
          )}
          {critique.followUpQuestion && (
            <div className="border-l-2 border-accent/60 bg-accent-muted/35 py-2 pl-3 pr-2.5 rounded-r-md">
              <p className="text-[11px] font-semibold uppercase tracking-wide text-accent">Push further</p>
              <div className="mt-0.5 text-xs leading-5 text-text-primary">
                <MarkdownViewer content={critique.followUpQuestion} />
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
