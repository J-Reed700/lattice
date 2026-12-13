import { useEffect, useId, useRef, useState, type KeyboardEvent } from 'react';

import { Button } from '@/components/ui/button';
import { isMacOS } from '@/config/shortcuts';
import { cn } from '@/lib/utils';
import { useDraft } from '@/shared/drafts/drafts';

import { COMMENT_KINDS, type CommentKind } from '../model/discussions';

/** What a composer hands over when the reader posts. */
export interface ComposerValue {
  kind: CommentKind;
  body: string;
  /** The code proposed for the lines; empty proposes removing them. `null` for a comment without one. */
  suggestion: string | null;
}

export interface CommentComposerProps {
  /** A new discussion, a reply in one, or a change to a comment already made. */
  mode: 'new' | 'reply' | 'edit';
  /** Names the text the reader is writing, for the field's label. */
  label: string;
  /**
   * Where unsent text waits when this unmounts (a column scrolled out of the strip and back keeps what was
   * written). Without one the text lives in the component, as an edit's does: it starts from the comment.
   */
  draftKey?: string | null;
  initial?: { kind?: CommentKind; body?: string; suggestion?: string | null };
  /** The lines the comment is on, to start a suggestion from. */
  quoted?: readonly string[];
  submitting?: boolean;
  /** What the backend refused with, shown beside the text it left as it was. */
  error?: string | null;
  onSubmit: (value: ComposerValue) => void;
  onCancel: () => void;
}

const SUBMIT_LABEL: Record<CommentComposerProps['mode'], string> = { new: 'Post', reply: 'Reply', edit: 'Save' };

const FIELD =
  'w-full resize-y rounded-md border border-border-default bg-surface px-2 py-1.5 text-ui text-text-primary placeholder:text-text-muted focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60';

/**
 * Writing a comment (design §12.4): a kind, Markdown, and optionally a
 * suggested replacement for the lines. ⌘↵ posts and Escape cancels, asking
 * first when something was typed. One composer serves a new discussion, a
 * reply and an edit; what each does with the text is its owner's.
 */
export function CommentComposer({
  mode,
  label,
  draftKey = null,
  initial,
  quoted,
  submitting = false,
  error = null,
  onSubmit,
  onCancel,
}: CommentComposerProps) {
  const [kept, keep] = useDraft(draftKey);
  const [local, setLocal] = useState(initial?.body ?? '');
  const body = draftKey ? kept : local;
  const setBody = draftKey ? keep : setLocal;
  const [kind, setKind] = useState<CommentKind>(initial?.kind ?? 'comment');
  const [suggestion, setSuggestion] = useState<string | null>(initial?.suggestion ?? null);
  const [confirming, setConfirming] = useState(false);
  const field = useRef<HTMLTextAreaElement>(null);
  const suggestionId = useId();

  // The text is where the reader starts, and where they come back to after a question about leaving.
  useEffect(() => {
    if (!confirming) field.current?.focus();
  }, [confirming]);

  const canPost = body.trim() !== '' && !submitting;
  // A suggestion still as it was offered (the lines themselves) is not something the reader wrote.
  const offered = (quoted ?? []).join('\n');
  const changed =
    mode === 'edit'
      ? body !== (initial?.body ?? '') || kind !== (initial?.kind ?? 'comment') || suggestion !== (initial?.suggestion ?? null)
      : body.trim() !== '' || (suggestion !== null && suggestion !== offered);

  const post = () => {
    if (canPost) onSubmit({ kind, body, suggestion });
  };

  /** Leaving with words typed asks first; the words are only gone once the reader says so. */
  const leave = () => {
    if (changed) setConfirming(true);
    else onCancel();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLFormElement>) => {
    if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      event.stopPropagation();
      post();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      leave();
    }
  };

  if (confirming) {
    return (
      <div
        role="alertdialog"
        aria-label="Discard this comment?"
        className="flex flex-col gap-2 rounded-md border border-border-default bg-surface p-2"
        onKeyDown={(event) => {
          if (event.key !== 'Escape') return;
          event.preventDefault();
          event.stopPropagation();
          setConfirming(false);
        }}
      >
        <p className="text-ui text-text-primary">Discard what you wrote?</p>
        <div className="flex gap-2">
          <Button type="button" size="sm" variant="destructive" onClick={onCancel}>
            Discard
          </Button>
          <Button type="button" size="sm" variant="outline" autoFocus onClick={() => setConfirming(false)}>
            Keep writing
          </Button>
        </div>
      </div>
    );
  }

  return (
    <form
      aria-label={label}
      className="flex flex-col gap-2"
      // Whichever of the form's controls has the focus, not only the text.
      onKeyDown={onKeyDown}
      onSubmit={(event) => {
        event.preventDefault();
        post();
      }}
    >
      <div role="group" aria-label="Kind" className="flex flex-wrap gap-1">
        {COMMENT_KINDS.map((option) => (
          <button
            key={option.kind}
            type="button"
            aria-pressed={kind === option.kind}
            onClick={() => setKind(option.kind)}
            className={cn(
              'h-6 rounded-md border px-2 text-xs transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
              kind === option.kind
                ? 'border-accent bg-accent-muted text-accent'
                : 'border-border-subtle text-text-secondary hover:bg-surface-raised hover:text-text-primary',
            )}
          >
            {option.label}
          </button>
        ))}
      </div>
      <textarea
        ref={field}
        aria-label={label}
        rows={3}
        value={body}
        disabled={submitting}
        placeholder="Write a comment. Markdown works."
        className={FIELD}
        onChange={(event) => setBody(event.target.value)}
      />
      {suggestion === null ? (
        <button
          type="button"
          className="self-start rounded-sm text-xs text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          onClick={() => setSuggestion((quoted ?? []).join('\n'))}
        >
          Suggest a change
        </button>
      ) : (
        <div className="flex flex-col gap-1">
          <label className="text-xs text-text-secondary" htmlFor={suggestionId}>
            Suggested replacement for the lines
          </label>
          <textarea
            id={suggestionId}
            rows={Math.min(8, Math.max(2, suggestion.split('\n').length))}
            value={suggestion}
            disabled={submitting}
            spellCheck={false}
            className={cn(FIELD, 'font-mono text-xs')}
            onChange={(event) => setSuggestion(event.target.value)}
          />
          <button
            type="button"
            className="self-start rounded-sm text-xs text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => setSuggestion(null)}
          >
            Remove the suggestion
          </button>
        </div>
      )}
      {error && (
        <p role="alert" className="text-xs text-danger-fg">
          {error}
        </p>
      )}
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs text-text-muted">{isMacOS() ? '⌘↵' : 'Ctrl+↵'} posts</span>
        <div className="flex items-center gap-1.5">
          <Button type="button" size="sm" variant="ghost" disabled={submitting} onClick={leave}>
            Cancel
          </Button>
          <Button type="submit" size="sm" disabled={!canPost}>
            {submitting ? 'Posting…' : SUBMIT_LABEL[mode]}
          </Button>
        </div>
      </div>
    </form>
  );
}
