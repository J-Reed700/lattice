import { useRef, useState } from 'react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';

import { MergeCompare } from './MergeCompare';
import { fileNameOf } from '../model/lineText';

import type { ConflictChoice, DialogRequest } from '../stores/dialogStore';

type ConflictRequest = Extract<DialogRequest, { kind: 'conflict' }>;

export interface ConflictDialogProps {
  request: ConflictRequest;
  /** Whether it is the question being asked now; the older ones wait behind it. */
  open: boolean;
  onChoose: (choice: ConflictChoice) => void;
}

const OPTION =
  'flex w-full flex-col gap-0.5 rounded-lg border border-border-subtle bg-surface-raised/60 px-3 py-2 text-left transition-colors duration-fast hover:border-border-default hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

/**
 * A file changed on disk while the person was editing it, so nothing was
 * saved. They can compare the two versions and save what they want to keep,
 * keep their own and overwrite the disk's, take the disk's and drop their
 * changes, or stop and decide later.
 */
export function ConflictDialog({ request, open, onChoose }: ConflictDialogProps) {
  const [comparing, setComparing] = useState(false);
  // What the right side of the comparison reads now. A ref, as typing in it is no reason to draw the dialog again.
  const merged = useRef(request.mine);
  // What the right side begins with each time the comparison is opened: the text being saved, then whatever the
  // person made of it, so opening it again after Back shows the same text "Save this" would save.
  const [starting, setStarting] = useState(request.mine);
  const name = fileNameOf(request.path);

  return (
    <Dialog open={open} onOpenChange={(next) => !next && onChoose({ kind: 'cancel' })}>
      <DialogContent className={comparing ? 'max-w-5xl' : undefined}>
        <DialogHeader>
          <DialogTitle>This file changed on disk</DialogTitle>
          <DialogDescription>
            <span className="font-medium text-text-secondary">{name}</span> was changed outside Lattice since you started
            editing it, so nothing has been saved.
          </DialogDescription>
        </DialogHeader>

        {comparing ? (
          <>
            <MergeCompare
              path={request.path}
              disk={request.disk.text}
              mine={starting}
              onChange={(text) => {
                merged.current = text;
              }}
              onSave={() => onChoose({ kind: 'save-merged', text: merged.current })}
            />
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => setComparing(false)}>
                Back
              </Button>
              <Button type="button" onClick={() => onChoose({ kind: 'save-merged', text: merged.current })}>
                Save this
              </Button>
            </DialogFooter>
          </>
        ) : (
          <>
            <div className="flex flex-col gap-2">
              <button
                type="button"
                className={OPTION}
                onClick={() => {
                  setStarting(merged.current);
                  setComparing(true);
                }}
              >
                <span className="text-sm font-medium text-text-primary">Compare</span>
                <span className="text-xs text-text-muted">
                  See both versions side by side, change yours, and save what you want to keep.
                </span>
              </button>
              <button type="button" className={OPTION} onClick={() => onChoose({ kind: 'keep-mine' })}>
                <span className="text-sm font-medium text-text-primary">Keep mine</span>
                <span className="text-xs text-text-muted">Replace the file on disk with your version.</span>
              </button>
              <button type="button" className={OPTION} onClick={() => onChoose({ kind: 'use-disk' })}>
                <span className="text-sm font-medium text-text-primary">Use the disk version</span>
                <span className="text-xs text-text-muted">Drop your changes and show the file as it is on disk.</span>
              </button>
            </div>
            <DialogFooter>
              <Button type="button" variant="outline" onClick={() => onChoose({ kind: 'cancel' })}>
                Cancel
              </Button>
            </DialogFooter>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
