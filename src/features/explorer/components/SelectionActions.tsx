import { GitBranch, MessageSquare } from 'lucide-react';

const ACTION =
  'inline-flex h-7 items-center gap-1.5 rounded-md px-2 text-[12px] font-medium text-text-secondary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.07)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-45';

/**
 * What a reader can do with the lines they picked, in a small bar under them.
 * Asking in the chat needs nothing more than the lines already going with the
 * next message; a tangent is a side conversation that stays with the code.
 */
export function SelectionActions({ label, problem, onAskTangent, onAskInChat }: {
  /** What was picked, for the bar's name: "lines 4–9 of main.rs". */
  label: string;
  /** Why a tangent cannot be asked about these lines, or `null` when it can. */
  problem: string | null;
  onAskTangent: () => void;
  /** Absent where there is no chat to ask in. */
  onAskInChat?: () => void;
}) {
  return (
    <div role="toolbar" aria-label={`Actions for ${label}`} className="flex items-center gap-0.5 rounded-lg border border-border-default bg-surface-overlay p-1 shadow-md">
      <button type="button" className={ACTION} disabled={problem !== null} title={problem ?? 'Ask a tangent about these lines (T)'} onClick={onAskTangent}>
        <GitBranch className="h-3.5 w-3.5 text-accent" strokeWidth={1.75} aria-hidden="true" />
        Ask a tangent
        <kbd className="rounded-sm bg-[hsl(var(--text-primary)/0.07)] px-1 font-mono text-[10px] text-text-muted" aria-hidden="true">T</kbd>
      </button>
      {onAskInChat && (
        <>
          <span aria-hidden="true" className="mx-0.5 h-3.5 w-px shrink-0 bg-border-subtle" />
          <button type="button" className={ACTION} title="Ask about these lines in the chat beside the file" onClick={onAskInChat}>
            <MessageSquare className="h-3.5 w-3.5 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
            Ask in the chat
          </button>
        </>
      )}
    </div>
  );
}
