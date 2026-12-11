import { useState } from 'react';

import { CheckCheck, Ellipsis, Pencil, RotateCcw, SlidersHorizontal, Trash2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { Menu, MenuItem, MenuSeparator } from '@/components/ui/Menu';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { RepositorySettingsDialog } from './RepositorySettingsDialog';
import { DeleteReviewDialog, RenameReviewDialog } from './ReviewDialogs';
import { useRenameReview, useSetReviewState } from '../api/queries';
import { useDeleteReviewAction } from '../hooks/useDeleteReviewAction';
import { baseName } from '../model/comparison';

type Open = 'rename' | 'settings' | 'delete';

export interface ReviewMenuProps {
  review: Wire.GitReviewDto;
  /** The review is gone: leave the page that showed it. */
  onDeleted: () => void;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** What can be done to the review as a whole: rename it, mark it done, change its repository's settings, delete it. */
export function ReviewMenu({ review, onDeleted }: ReviewMenuProps) {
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
      {open === 'settings' && review.root !== null && (
        <RepositorySettingsDialog root={review.root} repositoryName={baseName(review.root)} onClose={() => setOpen(null)} />
      )}
      {open === 'delete' && (
        <DeleteReviewDialog title={review.title} onCancel={() => setOpen(null)} onDelete={deleteReview} />
      )}
    </>
  );
}
