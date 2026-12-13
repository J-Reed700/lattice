import { useState } from 'react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog';

import { useSaveFile } from '../api/queries';
import { bufferKey, useBufferStore } from '../stores/bufferStore';

import type { DialogRequest } from '../stores/dialogStore';

type UnsavedRequest = Extract<DialogRequest, { kind: 'unsaved' }>;

export interface UnsavedDialogProps {
  request: UnsavedRequest;
  /** Whether it is the question being asked now; a conflict met while saving is asked in front of it. */
  open: boolean;
  /** `true` when it is fine to go on. */
  onChoose: (proceed: boolean) => void;
}

const bufferOf = (root: string, path: string) => useBufferStore.getState().buffers[bufferKey(root, path)];

/** Where a file is: its folder in the path, then its name. */
function Where({ path }: { path: string }) {
  const segments = path.split('/');
  return (
    <span className="min-w-0 truncate" title={path}>
      {segments.length > 1 && <span className="text-text-muted">{segments.slice(0, -1).join(' / ')} / </span>}
      <span className="font-medium text-text-primary">{segments[segments.length - 1]}</span>
    </span>
  );
}

/**
 * Asked before work is lost: some files have changes that are not saved.
 * Save writes each of them (a file that changed on disk meanwhile asks its own
 * question), Discard drops them, Cancel stays where the person is.
 */
export function UnsavedDialog({ request, open, onChoose }: UnsavedDialogProps) {
  const { save } = useSaveFile();
  const [saving, setSaving] = useState(false);
  const many = request.paths.length > 1;

  const saveAll = async () => {
    setSaving(true);
    try {
      for (const path of request.paths) {
        const buffer = bufferOf(request.root, path);
        if (buffer?.draft == null) continue;
        const result = await save(request.root, path, buffer.draft);
        // A file whose conflict was settled by taking the disk's version has nothing left to save, and the others still do.
        if (result.kind !== 'saved' && bufferOf(request.root, path)?.draft != null) break;
      }
    } finally {
      setSaving(false);
    }
    // Whatever is still unsaved (a save that failed, a conflict left for later) keeps the person here.
    if (request.paths.every((path) => bufferOf(request.root, path)?.draft == null)) onChoose(true);
  };

  const discardAll = () => {
    for (const path of request.paths) useBufferStore.getState().discard(request.root, path);
    onChoose(true);
  };

  return (
    <Dialog open={open} onOpenChange={(next) => !next && !saving && onChoose(false)}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{many ? 'Save your changes?' : 'Save your changes to this file?'}</DialogTitle>
          <DialogDescription>
            {many ? 'These files have changes that are not saved:' : 'This file has changes that are not saved:'}
          </DialogDescription>
        </DialogHeader>
        <ul className="flex max-h-48 flex-col gap-1 overflow-y-auto text-[13px] text-text-secondary">
          {request.paths.map((path) => (
            <li key={path} className="flex min-w-0">
              <Where path={path} />
            </li>
          ))}
        </ul>
        <DialogFooter>
          <Button type="button" variant="outline" disabled={saving} onClick={() => onChoose(false)}>
            Cancel
          </Button>
          <Button
            type="button"
            variant="outline"
            disabled={saving}
            onClick={discardAll}
            className="text-danger-fg hover:border-danger/35 hover:bg-danger-muted hover:text-danger-fg"
          >
            Discard
          </Button>
          <Button type="button" disabled={saving} onClick={() => void saveAll()}>
            {saving ? 'Saving…' : 'Save'}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
