import { ArrowRight, Check } from 'lucide-react';

import type * as Wire from '@/lib/bindings';

export interface StageRailProps {
  stages: Wire.StageLabelDto[];
  current: Wire.Stage;
  /** What the kind says to do at the current stage. */
  instruction: string;
  busy?: boolean;
  onSelect: (stage: Wire.Stage) => void;
}

export function StageRail({ stages, current, instruction, busy = false, onSelect }: StageRailProps) {
  const index = stages.findIndex((item) => item.stage === current);
  const next = stages[index + 1];

  return (
    <nav aria-label="Stages" className="flex flex-col gap-1.5">
      <div className="flex flex-wrap items-center gap-2">
        <ol className="m-0 inline-flex list-none flex-wrap items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-0.5">
          {stages.map(({ stage, label }, at) => {
            const isCurrent = stage === current;
            const done = at < index;
            return (
              <li key={stage}>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => onSelect(stage)}
                  aria-current={isCurrent ? 'step' : undefined}
                  className={`inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs transition-colors disabled:cursor-not-allowed disabled:opacity-60 ${
                    isCurrent
                      ? 'bg-surface font-semibold text-text-primary shadow-control'
                      : 'font-medium text-text-secondary hover:text-text-primary'
                  }`}
                >
                  {done ? (
                    <Check className="h-3.5 w-3.5 text-success-fg" aria-hidden="true" />
                  ) : (
                    <span
                      aria-hidden="true"
                      className={`grid h-4 w-4 place-items-center rounded-full font-mono text-xxs ${
                        isCurrent ? 'bg-accent-muted font-semibold text-accent' : 'bg-surface-raised text-text-secondary'
                      }`}
                    >
                      {at + 1}
                    </span>
                  )}
                  <span>{label}</span>
                  {done ? <span className="sr-only">(done)</span> : null}
                </button>
              </li>
            );
          })}
        </ol>
        {next ? (
          <button
            type="button"
            disabled={busy}
            onClick={() => onSelect(next.stage)}
            className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary shadow-control hover:border-border-strong hover:bg-surface-raised disabled:cursor-not-allowed disabled:opacity-60"
          >
            <span>Next: {next.label}</span>
            <ArrowRight className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        ) : (
          <span className="text-xs text-text-secondary">This is the last stage. Finish when you are done.</span>
        )}
      </div>
      <p className="m-0 text-xs text-text-secondary">{instruction} Any stage can be skipped.</p>
    </nav>
  );
}
