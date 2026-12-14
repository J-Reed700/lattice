import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { cardPreview } from '@/features/learning/recall/CardText';
import {
  useDeleteFlashcard,
  useResetFlashcardProgress,
} from '@/features/learning/recall/flashcards/useFlashcards';

export interface CardTarget {
  id: string;
  prompt: string;
}

export interface CardLifecycleDialogsProps {
  resetTarget: CardTarget | null;
  deleteTarget: CardTarget | null;
  onCloseReset: () => void;
  onCloseDelete: () => void;
  onResetComplete?: () => void;
  onDeleteComplete?: () => void;
}

/** Shared confirmation dialogs for resetting progress or permanently deleting a single flashcard. */
export function CardLifecycleDialogs({
  resetTarget,
  deleteTarget,
  onCloseReset,
  onCloseDelete,
  onResetComplete,
  onDeleteComplete,
}: CardLifecycleDialogsProps) {
  const resetProgress = useResetFlashcardProgress();
  const deleteCard = useDeleteFlashcard();

  return (
    <>
      <Dialog
        open={resetTarget !== null}
        onOpenChange={(open) => {
          if (!open && !resetProgress.isPending) {
            resetProgress.reset();
            onCloseReset();
          }
        }}
      >
        <DialogContent>
          <DialogTitle>Reset card progress?</DialogTitle>
          <DialogDescription>
            This clears review history for “{resetTarget ? cardPreview(resetTarget.prompt) : ''}” and makes it due right away.
          </DialogDescription>
          {resetProgress.isError && <p role="alert" className="text-sm text-danger-fg">{resetProgress.error.message}</p>}
          <div className="flex justify-end gap-2">
            <Button
              variant="ghost"
              disabled={resetProgress.isPending}
              onClick={() => {
                resetProgress.reset();
                onCloseReset();
              }}
            >
              Cancel
            </Button>
            <Button
              disabled={resetProgress.isPending}
              onClick={() => {
                if (!resetTarget) return;
                resetProgress.mutate(resetTarget.id, {
                  onSuccess: () => {
                    onCloseReset();
                    onResetComplete?.();
                  },
                });
              }}
            >
              {resetProgress.isPending ? 'Resetting…' : 'Reset progress'}
            </Button>
          </div>
        </DialogContent>
      </Dialog>

      <Dialog
        open={deleteTarget !== null}
        onOpenChange={(open) => {
          if (!open && !deleteCard.isPending) {
            deleteCard.reset();
            onCloseDelete();
          }
        }}
      >
        <DialogContent>
          <DialogTitle>Delete this card?</DialogTitle>
          <DialogDescription>
            This permanently removes “{deleteTarget ? cardPreview(deleteTarget.prompt) : ''}” and its review history.
          </DialogDescription>
          {deleteCard.isError && <p role="alert" className="text-sm text-danger-fg">{deleteCard.error.message}</p>}
          <div className="flex justify-end gap-2">
            <Button
              variant="ghost"
              disabled={deleteCard.isPending}
              onClick={() => {
                deleteCard.reset();
                onCloseDelete();
              }}
            >
              Cancel
            </Button>
            <Button
              variant="destructive"
              disabled={deleteCard.isPending}
              onClick={() => {
                if (!deleteTarget) return;
                deleteCard.mutate(deleteTarget.id, {
                  onSuccess: () => {
                    onCloseDelete();
                    onDeleteComplete?.();
                  },
                });
              }}
            >
              {deleteCard.isPending ? 'Deleting…' : 'Delete card'}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
