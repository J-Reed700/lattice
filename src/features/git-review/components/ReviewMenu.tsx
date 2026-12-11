import { useState } from 'react';

import { CheckCheck, Ellipsis, FileDown, MessageSquarePlus, Pencil, RotateCcw, SlidersHorizontal, Trash2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { Menu, MenuItem, MenuSeparator } from '@/components/ui/Menu';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { RepositorySettingsDialog } from './RepositorySettingsDialog';
import { DeleteReviewDialog, RenameReviewDialog } from './ReviewDialogs';
import { ReviewExportDialog } from './ReviewExportDialog';
import { useRenameReview, useSetReviewState } from '../api/queries';
import { useDeleteReviewAction } from '../hooks/useDeleteReviewAction';
import { useReviewChatActions } from '../hooks/useReviewChatActions';
import { baseName } from '../model/comparison';
import { plural } from '../model/format';
import { UNSENT_COMMENTS } from '../model/handoff';

type Open = 'rename' | 'settings' | 'delete' | 'export';

export interface ReviewMenuProps {
  review: Wire.GitReviewDto;
  /** The review is gone: leave the page that showed it. */
  onDeleted: () => void;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * What can be done to the review as a whole: hand its comments to the chat or
 * export them, rename it, mark it done, change its repository's settings,
 * delete it. Sending to the chat is offered where there is a chat to send to.
 */
export function ReviewMenu({ review, onDeleted }: ReviewMenuProps) {
  const chat = useReviewChatActions();
  const rename = useRenameReview();
  const setState = useSetReviewState();
  const deleteReview = useDeleteReviewAction(review.id, onDeleted);
  const [open, setOpen] = useState<Open | null>(null);
  const done = review.state === 'done';

  const toggleDone = async () => {
    try {
      await setState.mutateAsync({ reviewId: review.id, state: done ? 'open' : 'done' });
    } catch (error) {
      toast.error(done ? "Couldn't reopen the review" : "Couldn't mark the review done", { message: message(error) });
    }
  };

  return (
    <>
      <Menu
        label="Review actions"
        trigger={
          <IconButton label="More">
            <Ellipsis />
          </IconButton>
        }
      >
        {chat && (
          <MenuItem disabled={chat.busy || review.unsentComments === 0} onSelect={() => void chat.sendToChat(UNSENT_COMMENTS)}>
            <MessageSquarePlus aria-hidden="true" />
            {review.unsentComments > 0 ? `Send ${plural(review.unsentComments, 'comment', 'comments')} to chat` : 'Send to chat'}
          </MenuItem>
        )}
        <MenuItem onSelect={() => setOpen('export')}>
          <FileDown aria-hidden="true" />
          Export as Markdown…
        </MenuItem>
        <MenuSeparator />
        <MenuItem onSelect={() => setOpen('rename')}>
          <Pencil aria-hidden="true" />
          Rename…
        </MenuItem>
        <MenuItem onSelect={() => void toggleDone()}>
          {done ? <RotateCcw aria-hidden="true" /> : <CheckCheck aria-hidden="true" />}
          {done ? 'Reopen' : 'Mark done'}
        </MenuItem>
        {review.root !== null && (
          <MenuItem onSelect={() => setOpen('settings')}>
            <SlidersHorizontal aria-hidden="true" />
            Repository settings…
          </MenuItem>
        )}
        <MenuSeparator />
        <MenuItem variant="destructive" onSelect={() => setOpen('delete')}>
          <Trash2 aria-hidden="true" />
          Delete…
        </MenuItem>
      </Menu>

      {open === 'rename' && (
        <RenameReviewDialog
          title={review.title}
          onCancel={() => setOpen(null)}
          onSave={async (title) => {
            try {
              await rename.mutateAsync({ reviewId: review.id, title });
              return true;
            } catch (error) {
              toast.error("Couldn't rename the review", { message: message(error) });
              return false;
            }
          }}
        />
      )}
      {open === 'export' && <ReviewExportDialog review={review} onClose={() => setOpen(null)} />}
      {open === 'settings' && review.root !== null && (
        <RepositorySettingsDialog root={review.root} repositoryName={baseName(review.root)} onClose={() => setOpen(null)} />
      )}
      {open === 'delete' && (
        <DeleteReviewDialog title={review.title} onCancel={() => setOpen(null)} onDelete={deleteReview} />
      )}
    </>
  );
}
