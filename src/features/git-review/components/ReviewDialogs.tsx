import { useState, type FormEvent } from 'react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/Checkbox';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import { Input } from '@/components/ui/input';

const MAX_TITLE_LENGTH = 120;

export interface RenameReviewDialogProps {
  title: string;
  /** Resolves `true` once saved; the dialog stays open on `false`. */
  onSave: (title: string) => Promise<boolean>;
  onCancel: () => void;
}

/** A review's title: what the start screen and the palette call it. */
export function RenameReviewDialog({ title, onSave, onCancel }: RenameReviewDialogProps) {
  const [value, setValue] = useState(title);
  const [saving, setSaving] = useState(false);
  const trimmed = value.trim();

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (trimmed === '' || trimmed === title) return;
    setSaving(true);
    try {
      if (await onSave(trimmed)) onCancel();
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !saving && onCancel()}>
      <DialogContent className="sm:max-w-md">
        <form onSubmit={(event) => void submit(event)} className="contents">
          <DialogHeader>
            <DialogTitle>Rename review</DialogTitle>
            <DialogDescription>Only the name changes. What the review compares stays as it is.</DialogDescription>
          </DialogHeader>
          <Input
            label="Name"
            value={value}
            maxLength={MAX_TITLE_LENGTH}
            disabled={saving}
            onChange={(event) => setValue(event.target.value)}
          />
          <DialogFooter>
            <Button type="button" variant="outline" disabled={saving} onClick={onCancel}>
              Cancel
            </Button>
            <Button type="submit" disabled={saving || trimmed === '' || trimmed === title}>
              {saving ? 'Saving…' : 'Rename'}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export interface DeleteReviewDialogProps {
  /** The review's name; `null` when it could not be read to say. */
  title: string | null;
  /** Resolves `true` once deleted; the dialog stays open on `false`. */
  onDelete: (withConversations: boolean) => Promise<boolean>;
  onCancel: () => void;
}

/** Says what goes and what stays: the review, never the repository. The chats it started are kept unless ticked. */
export function DeleteReviewDialog({ title, onDelete, onCancel }: DeleteReviewDialogProps) {
  const [withConversations, setWithConversations] = useState(false);
  const [deleting, setDeleting] = useState(false);

  const remove = async () => {
    setDeleting(true);
    try {
      if (await onDelete(withConversations)) onCancel();
    } finally {
      setDeleting(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => !open && !deleting && onCancel()}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{title === null ? 'Delete this review?' : `Delete “${title}”?`}</DialogTitle>
          <DialogDescription>
            Its rounds and the files you marked viewed are deleted from Lattice. The repository isn&apos;t touched.
          </DialogDescription>
        </DialogHeader>
        <div className="rounded-lg bg-surface-sunken px-3.5 py-3 ring-1 ring-inset ring-border-subtle">
          <Checkbox
            checked={withConversations}
            disabled={deleting}
            onCheckedChange={setWithConversations}
            label="Also delete its conversations"
            description={
              withConversations
                ? 'Their messages go too. This can’t be undone.'
                : 'Kept, they stay in Explorer as chats about the folder.'
            }
          />
        </div>
        <DialogFooter>
          <Button type="button" variant="outline" disabled={deleting} onClick={onCancel}>
            Cancel
          </Button>
          <Button type="button" variant="destructive" disabled={deleting} onClick={() => void remove()}>
            {deleting ? 'Deleting…' : 'Delete'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
