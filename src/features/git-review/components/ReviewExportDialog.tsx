import { useState } from 'react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { useExportMarkdown } from '../api/chat';
import { saveTextFile } from '../hooks/saveTextFile';
import { plural } from '../model/format';
import { ALL_COMMENTS, exportFileName, UNSENT_COMMENTS } from '../model/handoff';

type Scope = 'unsent' | 'all';
type Destination = 'copy' | 'save';

export interface ReviewExportDialogProps {
  review: Wire.GitReviewDto;
  onClose: () => void;
}

const message = (error: unknown) => (error instanceof Error ? error.message : String(error));

/**
 * The review's comments as Markdown (design §10.8), the format "Send to chat"
 * uses with a title and the comparison on top, for pasting into any other
 * agent: copied to the clipboard or saved as a file. The scope is the unsent
 * comments or all of them; an export marks nothing sent.
 */
export function ReviewExportDialog({ review, onClose }: ReviewExportDialogProps) {
  const { unsentComments } = review;
  const [scope, setScope] = useState<Scope>(unsentComments > 0 ? 'unsent' : 'all');
  const [running, setRunning] = useState<Destination | null>(null);
  const { mutateAsync: exportMarkdown } = useExportMarkdown();

  const run = async (destination: Destination) => {
    setRunning(destination);
    try {
      const text = await exportMarkdown({ reviewId: review.id, scope: scope === 'unsent' ? UNSENT_COMMENTS : ALL_COMMENTS });
      if (destination === 'copy') {
        await navigator.clipboard.writeText(text);
        toast.success('Copied as Markdown', { message: `${plural(text.split('\n').length, 'line', 'lines')} on the clipboard.` });
      } else {
        const name = exportFileName(review.title);
        saveTextFile(name, text);
        toast.success('Saved as Markdown', { message: name });
      }
      onClose();
    } catch (error) {
      toast.error(destination === 'copy' ? "Couldn't copy the comments" : "Couldn't save the comments", { message: message(error) });
    } finally {
      setRunning(null);
    }
  };

  const busy = running !== null;
  return (
    <Dialog open onOpenChange={(open) => !open && !busy && onClose()}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>Export as Markdown</DialogTitle>
          <DialogDescription>
            The comments grouped by file, with the lines they are about, for pasting into Claude Code or any other agent.
          </DialogDescription>
        </DialogHeader>
        <fieldset className="grid gap-2" disabled={busy}>
          <legend className="sr-only">Which comments</legend>
          {(
            [
              { id: 'unsent', label: 'Comments not sent yet', detail: `${plural(unsentComments, 'comment', 'comments')} not sent to a chat yet.` },
              { id: 'all', label: 'All comments', detail: 'Every comment on the review, whether or not it was sent.' },
            ] as const
          ).map((option) => (
            <label
              key={option.id}
              className="flex cursor-pointer items-start gap-2.5 rounded-lg bg-surface-sunken px-3.5 py-3 ring-1 ring-inset ring-border-subtle"
            >
              <input
                type="radio"
                name="export-scope"
                checked={scope === option.id}
                onChange={() => setScope(option.id)}
                className="mt-1 accent-accent"
              />
              <span className="flex-1">
                <span className="block text-ui text-text-primary">{option.label}</span>
                <span className="block text-xs text-text-muted">{option.detail}</span>
              </span>
            </label>
          ))}
        </fieldset>
        <DialogFooter>
          <Button type="button" variant="outline" disabled={busy} onClick={onClose}>
            Cancel
          </Button>
          <Button type="button" variant="outline" disabled={busy} onClick={() => void run('save')}>
            {running === 'save' ? 'Saving…' : 'Save as file'}
          </Button>
          <Button type="button" disabled={busy} onClick={() => void run('copy')}>
            {running === 'copy' ? 'Copying…' : 'Copy'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
