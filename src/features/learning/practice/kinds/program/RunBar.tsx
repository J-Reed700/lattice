import { useState, type FormEvent } from 'react';

import { Play, Send } from 'lucide-react';

import type * as Wire from '@/lib/bindings';

export interface RunBarProps {
  signature: Wire.ProblemSignature;
  running: boolean;
  onRunExamples: () => void;
  onSubmit: () => void;
  onTryInput: (args: string[]) => void;
}

const SECONDARY =
  'inline-flex h-8 cursor-pointer items-center justify-center gap-1.5 rounded-lg border border-border-default bg-surface px-3 text-xs font-medium text-text-primary shadow-control hover:border-border-strong hover:bg-surface-raised disabled:cursor-not-allowed disabled:opacity-50';

export function RunBar({ signature, running, onRunExamples, onSubmit, onTryInput }: RunBarProps) {
  const [open, setOpen] = useState(false);
  const [args, setArgs] = useState<string[]>(signature.params.map(() => ''));
  const complete = args.every((value) => value.trim() !== '');

  const submitInput = (event: FormEvent) => {
    event.preventDefault();
    if (complete && !running) onTryInput(args.map((value) => value.trim()));
  };

  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex flex-wrap items-center gap-2">
        <button
          type="button"
          onClick={onRunExamples}
          disabled={running}
          className="inline-flex h-8 cursor-pointer items-center justify-center gap-1.5 rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover disabled:cursor-not-allowed disabled:opacity-50"
        >
          <Play className="h-3.5 w-3.5" aria-hidden="true" />
          <span>Run examples</span>
          <kbd className="rounded border border-action-fg/30 px-1.5 py-0.5 font-mono text-xxs">Ctrl+Enter</kbd>
        </button>
        <button type="button" onClick={() => setOpen((value) => !value)} aria-expanded={open} className={SECONDARY}>
          Try an input
        </button>
        <button type="button" onClick={onSubmit} disabled={running} className={SECONDARY}>
          <Send className="h-3.5 w-3.5" aria-hidden="true" />
          <span>Submit</span>
          <kbd className="rounded border border-border-default px-1.5 py-0.5 font-mono text-xxs text-text-secondary">
            Ctrl+Shift+Enter
          </kbd>
        </button>
      </div>
      {running ? (
        <p role="status" className="m-0 text-xs text-text-secondary">
          Running your code. You can keep editing.
        </p>
      ) : null}

      {open ? (
        <form
          onSubmit={submitInput}
          aria-label="Try an input"
          className="flex flex-wrap items-end gap-3 rounded-lg border border-border-subtle bg-surface-sunken p-3"
        >
          {signature.params.map((param, index) => (
            <div key={param.name} className="flex min-w-[8rem] flex-1 flex-col gap-1">
              <label htmlFor={`coding-input-${param.name}`} className="text-xs font-semibold text-text-primary">
                {param.name}
              </label>
              <input
                id={`coding-input-${param.name}`}
                value={args[index] ?? ''}
                onChange={(event) =>
                  setArgs((current) => current.map((value, at) => (at === index ? event.target.value : value)))
                }
                spellCheck={false}
                autoComplete="off"
                className="h-8 rounded-lg border border-border-default bg-surface px-2.5 font-mono text-xs text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
              />
            </div>
          ))}
          <div className="flex flex-col gap-1">
            <button
              type="submit"
              disabled={!complete || running}
              aria-describedby={!complete ? 'coding-input-reason' : undefined}
              className="inline-flex h-8 cursor-pointer items-center rounded-lg bg-action px-3.5 text-xs font-medium text-action-fg shadow-action hover:bg-action-hover disabled:cursor-not-allowed disabled:opacity-50"
            >
              Run input
            </button>
            {!complete ? (
              <span id="coding-input-reason" className="text-xs text-text-secondary">
                Fill in every argument, as Python values.
              </span>
            ) : null}
          </div>
        </form>
      ) : null}
    </div>
  );
}
