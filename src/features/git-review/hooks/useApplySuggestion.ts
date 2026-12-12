import { useCallback, useLayoutEffect, useRef, useState } from 'react';

import { dirtyPaths, isEditable, useFileBuffer, useSaveFile, type FileVersion } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { useAcceptDrafts } from '../api/discussions';
import { useReadForEdit } from '../api/readForEdit';
import { applySuggestion, SUGGESTION_MOVED } from '../model/applySuggestion';
import { sameText } from '../model/editText';
import { flushColumnEdits } from '../stores/editViewStore';

/** How long the toast that offers to take the change back stays. */
const UNDO_MS = 12_000;

export interface UseApplySuggestionInput {
  /** The repository's folder: the file is in it. */
  root: string;
  reviewId: string;
  /** The discussion the suggestion is in, for the lines it is on. */
  discussion: Wire.DiscussionDto;
  comment: Wire.CommentDto;
}

export interface ApplySuggestion {
  /** Reads the file and saves it with the lines replaced, then accepts the comment when it is the model's draft. */
  apply: () => void;
  working: boolean;
}

const failure = (error: unknown): string => (error instanceof Error ? error.message : String(error));

const UNSAVED_EDITS = 'This file has unsaved edits';

/** Whether the file has unsaved work, counting typing an Edit-mode column has not handed to the buffer yet. */
function unsavedIn(root: string, path: string): boolean {
  flushColumnEdits();
  return dirtyPaths(root).includes(path);
}

/**
 * Applies a suggestion comment to the file on disk (design §12.13): read the
 * file, replace the comment's lines if they still read as the comment recorded,
 * and save against the fingerprint of what was read. A file that changed since
 * (another suggestion applied meanwhile is one) is the shared dialog's conflict,
 * and lines that moved are said so. A toast offers Undo, which saves the text
 * before back against the new fingerprint. The model's draft is accepted only
 * once the suggestion is in the file: accepting cannot be taken back, and an
 * apply that finds the file unfit, or that the reader cancels, changes nothing.
 *
 * It goes through the buffer, as an editor does: the save is of the buffer's
 * text, and a save that is not made leaves no unsaved text behind.
 */
export function useApplySuggestion({ root, reviewId, discussion, comment }: UseApplySuggestionInput): ApplySuggestion {
  const { path } = discussion.anchor;
  const [working, setWorking] = useState(false);
  const read = useReadForEdit();
  const buffer = useFileBuffer(root, path);
  const { save } = useSaveFile();
  const accept = useAcceptDrafts();
  const latest = useRef({ buffer, save, read, discussion, comment, accept });
  useLayoutEffect(() => {
    latest.current = { buffer, save, read, discussion, comment, accept };
  });

  /** Saves `text` over the file as `from` read it: the new fingerprint once it is saved, `null` when the reader cancelled. */
  const write = useCallback(
    async (from: FileVersion, text: string): Promise<string | null> => {
      const { buffer: held, save: put } = latest.current;
      held.start(from);
      // Against the version `text` was made from: a file that is not that any more is a conflict, not something to write over.
      const result = await put(root, path, text, from.fingerprint);
      if (result.kind === 'saved') return result.fingerprint;
      // Not saved: nothing of this is left to ask about as unsaved work.
      held.discard();
      return null;
    },
    [path, root],
  );

  const undo = useCallback(
    async (applied: string, fingerprint: string, before: string) => {
      // Typed since the suggestion went in: taking it back would write over that.
      if (unsavedIn(root, path)) {
        toast.info(UNSAVED_EDITS, { message: 'Save or discard them, then undo the suggestion.' });
        return;
      }
      const saved = await write({ root, path, text: applied, fingerprint }, before);
      if (saved !== null) toast.success('Took the suggestion back');
    },
    [path, root, write],
  );

  const run = useCallback(async () => {
    const { read: look, comment: given, discussion: on, accept: acceptDrafts } = latest.current;
    const version = await look(root, path);
    if (!isEditable(version)) {
      toast.info("This file can't be edited", { message: version.reason });
      return;
    }
    if (unsavedIn(root, path)) {
      toast.info(UNSAVED_EDITS, { message: 'Save or discard them, then apply the suggestion.' });
      return;
    }
    const { anchor, quoted } = on;
    const next = applySuggestion(version.text, { startLine: anchor.startLine, lineCount: anchor.lineCount, quoted }, given.suggestion ?? '');
    if (next === null) {
      toast.warning("Couldn't apply the suggestion", { message: SUGGESTION_MOVED });
      return;
    }
    if (sameText(next, version.text)) {
      toast.info('The file already reads that way');
      return;
    }
    const fingerprint = await write(version, next);
    if (fingerprint === null) return;
    toast.success('Applied the suggestion', {
      duration: UNDO_MS,
      action: { label: 'Undo', onClick: () => void undo(next, fingerprint, version.text) },
    });
    // The suggestion is in the file, so the model's draft is the reader's comment now, by the path that accepts drafts.
    // A failure is told to the reader there; the file stays as it is, and the draft can be accepted from where it is.
    if (given.status === 'draft') await acceptDrafts.mutateAsync({ reviewId, commentIds: [given.id] }).catch(() => undefined);
  }, [path, reviewId, root, undo, write]);

  const apply = useCallback(() => {
    setWorking(true);
    void run()
      .catch((error: unknown) => toast.error("Couldn't apply the suggestion", { message: failure(error) }))
      .finally(() => setWorking(false));
  }, [run]);

  return { apply, working };
}
