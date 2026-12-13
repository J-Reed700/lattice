import type * as Wire from '@/lib/bindings';

import { HELP_MODES } from './helpModes';

export interface NewAttemptProps {
  choice: Wire.LearningPracticeMode;
  onChoose: (mode: Wire.LearningPracticeMode) => void;
  onStart: () => void;
  starting: boolean;
  busy: boolean;
}

export function NewAttempt({ choice, onChoose, onStart, starting, busy }: NewAttemptProps) {
  return (
    <div className="mt-4 grid gap-4 border-t border-border-subtle pt-4 md:grid-cols-[minmax(0,1fr)_auto] md:items-end">
      <fieldset className="min-w-0">
        <legend className="text-xs font-semibold text-text-primary">Help</legend>
        <div className="mt-2 grid gap-2 sm:grid-cols-3">
          {HELP_MODES.map((item) => (
            <label
              key={item.id}
              className={`cursor-pointer rounded-xl border p-3 transition-colors ${
                choice === item.id ? 'border-accent bg-accent-muted/30 ring-1 ring-accent/20' : 'border-border-subtle bg-bg/40 hover:border-border-default'
              }`}
            >
              <span className="flex items-center gap-2">
                <input
                  type="radio"
                  name="new-session-mode"
                  value={item.id}
                  checked={choice === item.id}
                  onChange={() => onChoose(item.id)}
                  className="h-4 w-4 shrink-0 appearance-none rounded-full border border-border-strong bg-surface transition-colors checked:border-[5px] checked:border-accent focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                />
                <span className="text-xs font-semibold text-text-primary">{item.help}</span>
              </span>
              <span className="mt-1.5 block text-xs leading-5 text-text-secondary">{item.description}</span>
            </label>
          ))}
        </div>
      </fieldset>
      <div>
        <button
          type="button"
          disabled={busy}
          onClick={onStart}
          className="inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover disabled:opacity-50"
        >
          {starting ? 'Starting…' : 'Start an attempt'}
        </button>
        {busy && !starting && <p className="mt-1.5 text-xs text-text-muted">Another action is in progress.</p>}
      </div>
    </div>
  );
}
