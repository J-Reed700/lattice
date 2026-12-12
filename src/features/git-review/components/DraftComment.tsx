import { useState } from 'react';

import { Check, Pencil, Sparkles, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import type * as Wire from '@/lib/bindings';

import { CommentBody, KindChip } from './CommentBody';
import { CommentComposer } from './CommentComposer';
import { useAcceptDrafts, useDismissDrafts, useEditComment } from '../api/discussions';
import { suggestionEdit } from '../model/discussions';
import { whenAgo } from '../model/format';

export interface DraftCommentProps {
  reviewId: string;
  /** A comment the assistant wrote that the reader has not accepted. */
  comment: Wire.CommentDto;
}

/**
 * A comment the model drafted (design §4.4): drawn apart, with a dashed
 * border, until the reader accepts it. It is not part of the reader's record
 * until they do, and nothing is sent or published from it before. They can
 * change its words first, or throw it away.
 */
export function DraftComment({ reviewId, comment }: DraftCommentProps) {
  const [editing, setEditing] = useState(false);
  const accept = useAcceptDrafts();
  const dismiss = useDismissDrafts();
  const edit = useEditComment();

  return (
    <div
      data-comment={comment.id}
      className="flex flex-col gap-1.5 rounded-md border border-dashed border-accent/60 bg-accent-muted/25 p-2"
    >
      <p className="flex items-center gap-1.5 text-xs text-text-secondary">
        <Sparkles aria-hidden="true" className="h-3 w-3 text-accent" />
        <span className="font-medium text-text-primary">Draft · from chat</span>
        <KindChip kind={comment.kind} />
        <span className="text-text-muted">{whenAgo(comment.createdAt)}</span>
      </p>
      {editing ? (
        <CommentComposer
          mode="edit"
          label="Edit the draft"
          initial={{ kind: comment.kind, body: comment.body, suggestion: comment.suggestion }}
          submitting={edit.isPending}
          error={edit.error?.message ?? null}
          onSubmit={({ kind, body, suggestion }) =>
            edit.mutate(
              { reviewId, commentId: comment.id, kind, body, suggestion: suggestionEdit(comment.suggestion, suggestion) },
              { onSuccess: () => setEditing(false) },
            )
          }
          onCancel={() => {
            edit.reset();
            setEditing(false);
          }}
        />
      ) : (
        <>
          <CommentBody body={comment.body} suggestion={comment.suggestion} />
          <div className="flex gap-1">
            <Button
              type="button"
              size="sm"
              title="Accept the draft (a)"
              disabled={accept.isPending}
              onClick={() => accept.mutate({ reviewId, commentIds: [comment.id] })}
            >
              <Check aria-hidden="true" />
              Accept
            </Button>
            <Button type="button" size="sm" variant="outline" onClick={() => setEditing(true)}>
              <Pencil aria-hidden="true" />
              Edit
            </Button>
            <Button
              type="button"
              size="sm"
              variant="ghost"
              title="Dismiss the draft (d)"
              disabled={dismiss.isPending}
              onClick={() => dismiss.mutate({ reviewId, commentIds: [comment.id] })}
            >
              <X aria-hidden="true" />
              Dismiss
            </Button>
          </div>
        </>
      )}
    </div>
  );
}
