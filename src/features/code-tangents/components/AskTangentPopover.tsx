import { useEffect, useState } from 'react';

import { GitBranch } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Textarea } from '@/components/ui/textarea';
import { markHintSeen } from '@/shared/discoverability/hints';

import { useAskCodeTangent } from '../api/queries';
import { anchorProblem, describeAnchor, type CodeAnchor, type CodeTangent } from '../model/anchor';

/**
 * The question box that opens right after "Ask" on a fresh selection, before a
 * tangent exists. Enter asks and creates the tangent; Escape puts the box away.
 * A failure stays in the box, with the question, so nothing typed is lost. A
 * question on its way cannot be called back, so the box stays until it is
 * answered: Cancel and Escape wait.
 * Lines a tangent cannot hold are said so before anything is asked. The owner
 * may keep the question (`draft`, `onDraftChange`) so it outlives the box: a
 * column scrolling out of the strip takes its box with it.
 */
export function AskTangentPopover({ anchor, onAsked, onCancel, draft, onDraftChange }: {
  anchor: CodeAnchor;
  onAsked: (tangent: CodeTangent) => void;
  onCancel: () => void;
  draft?: string;
  onDraftChange?: (question: string) => void;
}) {
  const { ask, asking } = useAskCodeTangent();
  useEffect(() => {
    markHintSeen('explorer.codeTangent');
  }, []);
  const [typed, setTyped] = useState('');
  const question = draft ?? typed;
  const setQuestion = (text: string) => {
    setTyped(text);
    onDraftChange?.(text);
  };
  const [failure, setFailure] = useState<string | undefined>();
  const problem = anchorProblem(anchor);
  const error = problem ?? failure;
  const ready = question.trim().length > 0 && !asking && problem === null;

  const submit = async () => {
    if (!ready) return;
    setFailure(undefined);
    try {
      onAsked(await ask(anchor, question));
    } catch (cause) {
      setFailure(cause instanceof Error ? cause.message : String(cause));
    }
  };

  return (
    <form
      role="dialog"
      aria-label={`Ask about ${describeAnchor(anchor)}`}
      onSubmit={(event) => {
        event.preventDefault();
        void submit();
      }}
      onKeyDown={(event) => {
        if (event.key === 'Escape') {
          event.preventDefault();
          event.stopPropagation();
          if (!asking) onCancel();
        }
      }}
      className="w-[22rem] max-w-[calc(100vw-1.5rem)] rounded-lg border border-border-default bg-surface-overlay p-3 shadow-lg"
    >
      <p className="mb-2 flex items-center gap-1.5 text-xs font-medium text-text-secondary">
        <GitBranch className="h-3.5 w-3.5 text-accent" aria-hidden="true" />
        <span className="min-w-0 truncate">Ask about {describeAnchor(anchor)}</span>
      </p>
      <Textarea
        aria-label="Your question"
        autoFocus
        rows={2}
        resize="none"
        value={question}
        disabled={asking}
        placeholder="What would you like to know about these lines?"
        error={error}
        onChange={(event) => setQuestion(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && !event.shiftKey && !event.nativeEvent.isComposing) {
            event.preventDefault();
            void submit();
          }
        }}
      />
      <div className="mt-2 flex items-center justify-between gap-2">
        <span className="text-xxs text-text-muted">Enter to ask · Esc to cancel</span>
        <span className="flex gap-1.5">
          <Button type="button" variant="ghost" size="sm" disabled={asking} onClick={onCancel}>Cancel</Button>
          <Button type="submit" size="sm" disabled={!ready}>{asking ? 'Asking…' : 'Ask'}</Button>
        </span>
      </div>
    </form>
  );
}
