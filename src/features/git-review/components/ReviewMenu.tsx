import { CheckCheck, Ellipsis, FileDown, MessageSquarePlus, Pencil, RotateCcw, SlidersHorizontal, Trash2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { Menu, MenuItem, MenuSeparator } from '@/components/ui/Menu';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { RepositorySettingsDialog } from './RepositorySettingsDialog';
import { DeleteReviewDialog, RenameReviewDialog } from './ReviewDialogs';
import { ReviewExportDialog } from './ReviewExportDialog';
import { useRenameReview, useSetReviewState } from '../api/queries';
import { reviewSourceKindOf, type DomainComparisonSpecDto, type ReviewSourceKindDto } from '../api/reviewTypes';
import { useConfirmUnsavedEdits } from '../hooks/useConfirmUnsavedEdits';
import { useDeleteReviewAction } from '../hooks/useDeleteReviewAction';
import { useReviewChatActions } from '../hooks/useReviewChatActions';
import { baseName } from '../model/comparison';
import { isGitSource } from '../model/contentKind';
import { plural } from '../model/format';
import { UNSENT_COMMENTS } from '../model/handoff';

/** The dialogs the menu opens. The owner keeps them apart from the menu, so they outlive whatever shows the menu. */
export type ReviewDialog = 'rename' | 'settings' | 'delete' | 'export';

export interface ReviewMenuProps {
  review: Wire.GitReviewDto;
  /** A dialog was chosen: it is shown by `ReviewMenuDialogs`, wherever the owner keeps it. */
  onOpen: (dialog: ReviewDialog) => void;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * What can be done to the review as a whole: hand its comments to the chat or
 * export them, rename it, mark it done, change its repository's settings,
 * delete it. Sending to the chat is offered where there is a chat to send to.
 */
export function ReviewMenu({ review, onOpen }: ReviewMenuProps) {
  const chat = useReviewChatActions();
  const setState = useSetReviewState();
  const done = review.state === 'done';
  const sourceKind = reviewSourceKindOf({
    sourceKind: (review as { sourceKind?: ReviewSourceKindDto }).sourceKind,
    comparison: review.comparison as DomainComparisonSpecDto,
  });
  const gitSource = isGitSource(sourceKind);

  const toggleDone = async () => {
    try {
      await setState.mutateAsync({ reviewId: review.id, state: done ? 'open' : 'done' });
    } catch (error) {
      toast.error(done ? "Couldn't reopen the review" : "Couldn't mark the review done", { message: message(error) });
    }
  };

  return (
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
      <MenuItem onSelect={() => onOpen('export')}>
        <FileDown aria-hidden="true" />
        Export as Markdown…
      </MenuItem>
      <MenuSeparator />
      <MenuItem onSelect={() => onOpen('rename')}>
        <Pencil aria-hidden="true" />
        Rename…
      </MenuItem>
      <MenuItem onSelect={() => void toggleDone()}>
        {done ? <RotateCcw aria-hidden="true" /> : <CheckCheck aria-hidden="true" />}
        {done ? 'Reopen' : 'Mark done'}
      </MenuItem>
      {review.root !== null && gitSource && (
        <MenuItem onSelect={() => onOpen('settings')}>
          <SlidersHorizontal aria-hidden="true" />
          Repository settings…
        </MenuItem>
      )}
      <MenuSeparator />
      <MenuItem variant="destructive" onSelect={() => onOpen('delete')}>
        <Trash2 aria-hidden="true" />
        Delete…
      </MenuItem>
    </Menu>
  );
}

export interface ReviewMenuDialogsProps {
  review: Wire.GitReviewDto;
  /** The dialog the menu chose; `null` for none. */
  dialog: ReviewDialog | null;
  onClose: () => void;
  /** The review is gone: leave the page that showed it. */
  onDeleted: () => void;
}

/**
 * The menu's dialogs. They are modal, and the toolbar that holds the menu can
 * fold away (hidden, and only peeking over the columns) while one is open, so
 * they are rendered by the toolbar itself, outside anything that folds.
 */
export function ReviewMenuDialogs({ review, dialog, onClose, onDeleted }: ReviewMenuDialogsProps) {
  const rename = useRenameReview();
  const deleteReview = useDeleteReviewAction(review.id, onDeleted);
  const confirmEdits = useConfirmUnsavedEdits(review.root);

  return (
    <>
      {dialog === 'rename' && (
        <RenameReviewDialog
          title={review.title}
          onCancel={onClose}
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
      {dialog === 'export' && <ReviewExportDialog review={review} onClose={onClose} />}
      {dialog === 'settings' && review.root !== null && (
        <RepositorySettingsDialog root={review.root} repositoryName={baseName(review.root)} onClose={onClose} />
      )}
      {dialog === 'delete' && (
        <DeleteReviewDialog
          title={review.title}
          onCancel={onClose}
          // The page is left once the review is gone, with the columns the edits are typed in: they are asked about first.
          onDelete={async (withConversations) => (await confirmEdits()) && deleteReview(withConversations)}
        />
      )}
    </>
  );
}
