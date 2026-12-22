import { useState } from 'react';

import { Pencil, Trash2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import type * as Wire from '@/lib/bindings';

import { CommentBody, KindChip } from './CommentBody';
import { CommentComposer } from './CommentComposer';
import { ForgeComment } from './forge/ForgeComment';
import { PublishBadge } from './forge/PublishBadge';
import { useDeleteComment, useEditComment } from '../api/discussions';
import { authorLabel, canChangeComment, suggestionEdit } from '../model/discussions';
import { whenAgo } from '../model/format';

export interface CommentItemProps {
  reviewId: string;
  /** The discussion the comment is in. */
  discussion: Wire.DiscussionDto;
  /** A comment in the reader's record: the reader's own, or the assistant's once accepted, or the code host's. */
  comment: Wire.CommentDto;
}

/** One comment in a discussion: who and when, its words, and, for the reader's and the assistant's, edit and delete. */
export function CommentItem({ reviewId, discussion, comment }: CommentItemProps) {
  const [editing, setEditing] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const edit = useEditComment();
  const remove = useDeleteComment();
  // Posted or not, a comment that is on the code host is the host's: it can't be changed here.
  const changeable = canChangeComment(comment) && comment.publishState !== 'published';

  // What someone wrote on the code host is read-only, and drawn with its author (design §12.11).
  if (comment.author === 'forge') return <ForgeComment comment={comment} />;

  return (
    <div data-comment={comment.id} className="flex flex-col gap-1">
      <p className="flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs text-text-secondary">
        <span className="font-medium text-text-primary">{authorLabel(comment.author)}</span>
        <KindChip kind={comment.kind} />
        <span className="text-text-muted">
          {whenAgo(comment.createdAt)}
          {comment.editedAt !== null && ' · edited'}
        </span>
        {changeable && !editing && !deleting && (
          <span className="ml-auto flex">
            <IconButton label="Edit comment" onClick={() => setEditing(true)}>
              <Pencil />
            </IconButton>
            <IconButton label="Delete comment" onClick={() => setDeleting(true)}>
              <Trash2 />
            </IconButton>
          </span>
        )}
      </p>
      {editing ? (
        <CommentComposer
          mode="edit"
          label="Edit comment"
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
        <CommentBody body={comment.body} suggestion={comment.suggestion} />
      )}
      <PublishBadge reviewId={reviewId} discussion={discussion} comment={comment} />
      {deleting && (
        <div role="alertdialog" aria-label="Delete this comment?" className="flex items-center gap-2 text-xs text-text-secondary">
          <span>Delete this comment?</span>
          <button
            type="button"
            className="rounded-sm font-medium text-danger-fg underline-offset-4 hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            disabled={remove.isPending}
            onClick={() => remove.mutate({ reviewId, commentId: comment.id }, { onSettled: () => setDeleting(false) })}
          >
            Delete
          </button>
          <button
            type="button"
            className="rounded-sm underline-offset-4 hover:text-text-primary hover:underline focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => setDeleting(false)}
          >
            Keep it
          </button>
        </div>
      )}
    </div>
  );
}
