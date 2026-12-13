import { useRef, useState } from 'react';

import { Check, NotebookPen, X } from 'lucide-react';

import { Dialog, DialogClose, DialogContent, DialogDescription, DialogTitle } from '@/components/ui/dialog';
import { useCaptureToJournalMutation } from '@/features/reading/hooks/useCaptureToJournalMutation';

interface JournalCapturePreviewProps {
  content: string;
  onClose: () => void;
  onOpenNote: (_id: string) => void;
}

export function JournalCapturePreview({ content, onClose, onOpenNote }: JournalCapturePreviewProps) {
  const { mutateAsync: captureToJournal } = useCaptureToJournalMutation();
  const pendingRef = useRef(false);
  const [isSaving, setIsSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [saved, setSaved] = useState<{ noteId: string; noteTitle: string } | null>(null);

  const save = async () => {
    if (pendingRef.current || saved) return;
    pendingRef.current = true;
    setIsSaving(true);
    setError(null);
    try {
      const savedNote = await captureToJournal(content);
      setSaved(savedNote);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : 'Please try again.');
    } finally {
      pendingRef.current = false;
      setIsSaving(false);
    }
  };

  return (
    <Dialog open onOpenChange={(open) => { if (!open && !pendingRef.current) onClose(); }}>
      <DialogContent
        unstyled
        hideClose
        overlayClassName="fixed inset-0 z-70 bg-overlay"
        className="capture-preview fixed left-1/2 top-1/2 z-71 w-[calc(100vw-32px)] max-w-lg -translate-x-1/2 -translate-y-1/2 rounded-2xl border border-border-default bg-surface-overlay p-6 shadow-lg"
      >
        <div className="flex items-start justify-between gap-4">
          <div>
            <NotebookPen className="mb-3 h-5 w-5 text-accent" strokeWidth={1.65} />
            <DialogTitle asChild><h2 className="font-sans text-lg font-semibold tracking-[-0.02em] text-text-primary">{saved ? 'A thought worth keeping.' : 'Keep this passage'}</h2></DialogTitle>
            <DialogDescription asChild><p className="mt-1.5 text-sm leading-relaxed text-text-secondary">
              {saved ? `Saved to ${saved.noteTitle || 'your journal'}.` : 'Add the passage and its source attribution to your journal using your capture destination.'}
            </p></DialogDescription>
          </div>
          <DialogClose aria-label="Close capture preview" disabled={isSaving} className="inline-flex h-7 w-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40"><X size={16} /></DialogClose>
        </div>
        <blockquote className="my-5 max-h-[35vh] overflow-auto whitespace-pre-wrap border-l-2 border-accent pl-4 font-serif text-base leading-relaxed text-text-primary">{content.replace(/^> ?/gm, '')}</blockquote>
        {error && <p role="alert" className="mb-4 text-sm text-danger-fg">Couldn't save this passage. {error}</p>}
        <div className="flex items-center justify-end gap-2">
          {saved ? <>
            <span role="status" className="mr-auto flex items-center gap-1.5 text-ui font-medium text-success-fg"><Check size={15} />Saved</span>
            <button type="button" onClick={onClose} className="inline-flex h-8 items-center rounded-lg px-3 text-ui font-medium text-text-secondary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring">Keep reading</button>
            <button type="button" onClick={() => onOpenNote(saved.noteId)} className="inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-ui font-medium text-action-fg shadow-action transition-colors duration-fast hover:bg-action-hover focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring">Open entry</button>
          </> : <>
            <button type="button" disabled={isSaving} onClick={onClose} className="inline-flex h-8 items-center rounded-lg px-3 text-ui font-medium text-text-secondary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40">Cancel</button>
            <button type="button" disabled={isSaving} onClick={() => void save()} className="inline-flex h-8 items-center rounded-lg bg-action px-3.5 text-ui font-medium text-action-fg shadow-action transition-colors duration-fast hover:bg-action-hover focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-60">{isSaving ? 'Saving…' : 'Add to journal'}</button>
          </>}
        </div>
      </DialogContent>
    </Dialog>
  );
}
