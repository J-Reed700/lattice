import { useEffect, useRef, useState } from 'react';

import { ChevronDown, ChevronRight } from 'lucide-react';

import { Button } from '@/components/ui/button';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { clearDraft, readDraft } from '@/shared/drafts/drafts';

import { ApplySuggestion } from './ApplySuggestion';
import { KindChip } from './CommentBody';
import { CommentComposer } from './CommentComposer';
import { CommentItem } from './CommentItem';
import { DraftComment } from './DraftComment';
import { ForgeThreadReply, ForgeThreadResolve } from './forge/ForgeThreadActions';
import { useAddComment, useSetDiscussionState } from '../api/discussions';
import {
  anchorLabel,
  canApplySuggestion,
  commentCount,
  excerpt,
  hasDrafts,
  isFileGone,
  isOutdated,
  isResolved,
} from '../model/discussions';

export interface DiscussionWidgetProps {
  discussion: Wire.DiscussionDto;
  reviewId: string;
  /** Shown as one line: the first comment's words and how many there are. */
  folded: boolean;
  /** The discussion the keys act on: it takes focus when it becomes this one by a key. */
  focused: boolean;
  onToggleFold: () => void;
  onFocusDiscussion: () => void;
  /**
   * The repository's folder when a suggestion here can be put in the file on disk (the review's head is the files
   * there, and Edit mode is off); `null` or left out, no suggestion has an Apply.
   */
  applyRoot?: string | null;
}

/** Where unsent reply text waits. */
export const replyDraftKey = (discussionId: string): string => `git-review:reply:${discussionId}`;

const LINK_BUTTON =
  'rounded-sm text-xs text-text-secondary underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

/**
 * One discussion (design §12.4): its comments in the order they were written,
 * the model's drafts among them drawn apart, and the means to reply, resolve
 * or reopen it. A resolved discussion is a line until it is unfolded. An
 * outdated discussion (its lines changed in a later round), or one on a file
 * the round no longer has, quotes the lines it was written on, since they are
 * no longer on the screen.
 */
export function DiscussionWidget({
  discussion,
  reviewId,
  folded,
  focused,
  onToggleFold,
  onFocusDiscussion,
  applyRoot = null,
}: DiscussionWidgetProps) {
  const root = useRef<HTMLElement>(null);
  const key = replyDraftKey(discussion.id);
  // A reply begun before this was scrolled out of its column and back is still there to finish.
  const [replying, setReplying] = useState(() => readDraft(key) !== '');
  const setState = useSetDiscussionState();
  const reply = useAddComment();
  // A thread imported from the code host belongs to it: it is read there, answered there and resolved there.
  const imported = discussion.origin === 'forge';
  const outdated = isOutdated(discussion);
  const gone = isFileGone(discussion);
  const resolved = isResolved(discussion);
  const [first] = discussion.comments;
  const place = anchorLabel(discussion.anchor);
  const lastComment = discussion.comments[discussion.comments.length - 1];
  // Under a suggestion Reply shares the line with Apply, so the two ways to answer it are read together.
  const replyBesideApply =
    applyRoot !== null && !imported && !replying && lastComment !== undefined && canApplySuggestion(discussion, lastComment);
  const replyButton = (
    <button type="button" className={cn(LINK_BUTTON, !replyBesideApply && 'self-start')} onClick={() => setReplying(true)}>
      Reply
    </button>
  );

  // Walked to by a key: the discussion takes focus, unless the reader is already working inside it.
  useEffect(() => {
    const node = root.current;
    if (!focused || !node || node.contains(document.activeElement)) return;
    node.focus({ preventScroll: true });
    // The diff scrolls itself to an inline discussion; the band of outdated ones has no such help.
    if (outdated) node.scrollIntoView?.({ block: 'nearest' });
  }, [focused, outdated]);

  return (
    <article
      ref={root}
      tabIndex={0}
      data-discussion={discussion.id}
      aria-label={`Discussion on ${place}, ${hasDrafts(discussion) ? 'draft' : resolved ? 'resolved' : 'open'}`}
      className={cn(
        'review-discussion flex flex-col gap-2 rounded-lg border bg-surface p-2.5 text-left',
        'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
        focused ? 'border-accent' : 'border-border-default',
        resolved && 'opacity-80',
      )}
      onFocusCapture={onFocusDiscussion}
      onPointerDownCapture={onFocusDiscussion}
    >
      <header className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs">
        <button
          type="button"
          aria-expanded={!folded}
          aria-label={folded ? `Show the discussion on ${place}` : `Fold the discussion on ${place}`}
          className="flex h-5 w-5 shrink-0 items-center justify-center rounded-sm text-text-muted hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          onClick={onToggleFold}
        >
          {folded ? <ChevronRight aria-hidden="true" className="h-3.5 w-3.5" /> : <ChevronDown aria-hidden="true" className="h-3.5 w-3.5" />}
        </button>
        {first && <KindChip kind={first.kind} />}
        <span className="shrink-0 text-text-secondary">{place}</span>
        {resolved && <span className="shrink-0 rounded-[4px] bg-success-muted px-1.5 text-xxs font-semibold uppercase leading-4 text-success-fg">Resolved</span>}
        {folded && first ? (
          <span className="min-w-0 flex-1 truncate text-text-muted">
            {excerpt(first.body)} · {commentCount(discussion)}
          </span>
        ) : (
          <span className="flex-1" />
        )}
        {imported ? (
          <ForgeThreadResolve discussion={discussion} reviewId={reviewId} />
        ) : (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={setState.isPending}
            onClick={() =>
              setState.mutate({ reviewId, discussionId: discussion.id, state: resolved ? 'open' : 'resolved' })
            }
          >
            {resolved ? 'Reopen' : 'Resolve'}
          </Button>
        )}
      </header>
      {!folded && (
        <>
          {(outdated || gone) && (
            <div className="flex flex-col gap-1">
              <p className="text-xs text-warning-fg">
                {gone ? 'The file this was written on is not in this round.' : 'The lines this was written on have changed since.'}
              </p>
              <pre
                aria-label="The lines it was written on"
                className="max-h-40 overflow-auto rounded-md border border-border-subtle bg-surface-sunken px-2 py-1.5 font-mono text-xs text-text-secondary"
              >
                {discussion.quoted.join('\n')}
              </pre>
            </div>
          )}
          <div className="flex flex-col gap-2.5">
            {discussion.comments.map((comment) => (
              // One element for the comment whichever it is: a draft that is accepted becomes the reader's, and an Apply under it carries on.
              <div key={comment.id} className="flex flex-col gap-1.5">
                {comment.status === 'draft' ? (
                  <DraftComment reviewId={reviewId} comment={comment} />
                ) : (
                  <CommentItem reviewId={reviewId} discussion={discussion} comment={comment} />
                )}
                {applyRoot !== null && canApplySuggestion(discussion, comment) && (
                  <ApplySuggestion root={applyRoot} reviewId={reviewId} discussion={discussion} comment={comment}>
                    {replyBesideApply && comment === lastComment ? replyButton : null}
                  </ApplySuggestion>
                )}
              </div>
            ))}
          </div>
          {imported ? (
            <ForgeThreadReply discussion={discussion} reviewId={reviewId} />
          ) : replying ? (
            <CommentComposer
              mode="reply"
              label="Reply"
              draftKey={key}
              quoted={discussion.quoted}
              submitting={reply.isPending}
              error={reply.error?.message ?? null}
              onSubmit={({ kind, body, suggestion }) =>
                reply.mutate(
                  { reviewId, discussionId: discussion.id, kind, body, suggestion },
                  {
                    // A reply here stays in Lattice, in a linked review too: the host takes a reply into a thread
                    // it has, and this discussion is not on it yet, so the review would be refused with the reply in it.
                    onSuccess: () => {
                      clearDraft(key);
                      setReplying(false);
                    },
                  },
                )
              }
              onCancel={() => {
                clearDraft(key);
                reply.reset();
                setReplying(false);
              }}
            />
          ) : replyBesideApply ? null : (
            replyButton
          )}
        </>
      )}
    </article>
  );
}
