import { useCallback, useLayoutEffect, useRef, useState } from 'react';

import { isEditable, useFileBuffer, useSaveFile, type FileVersion } from '@/features/file-edit';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { useAcceptDrafts } from '../api/discussions';
import { useReadForEdit } from '../api/readForEdit';
import { applySuggestion, SUGGESTION_MOVED } from '../model/applySuggestion';
import { sameText } from '../model/editText';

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
  /** Accepts the comment first when it is the model's draft, reads the file and saves it with the lines replaced. */
  apply: () => void;
  working: boolean;
}

const failure = (error: unknown): string => (error instanceof Error ? error.message : String(error));

/**
 * Applies a suggestion comment to the file on disk (design §12.13): read the
 * file, replace the comment's lines if they still read as the comment recorded,
 * and save against the fingerprint of what was read. A file that changed since
 * is the shared dialog's conflict, and lines that moved are said so. A toast
 * offers Undo, which saves the text before back against the new fingerprint.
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
  const latest = useRef({ buffer, save, read, discussion, comment });
  useLayoutEffect(() => {
    latest.current = { buffer, save, read, discussion, comment };
  });

  /** Saves `text` over the file as `from` read it: the new fingerprint once it is saved, `null` when the reader cancelled. */
  const write = useCallback(
    async (from: FileVersion, text: string): Promise<string | null> => {
      const { buffer: held, save: put } = latest.current;
      held.start(from);
      const result = await put(root, path, text);
      if (result.kind === 'saved') return result.fingerprint;
      // Not saved: nothing of this is left to ask about as unsaved work.
      held.discard();
      return null;
    },
    [path, root],
  );

  const undo = useCallback(
    async (applied: string, fingerprint: string, before: string) => {
      const saved = await write({ root, path, text: applied, fingerprint }, before);
      if (saved !== null) toast.success('Took the suggestion back');
    },
    [path, root, write],
  );

  const run = useCallback(async () => {
    const { buffer: held, read: look, comment: given, discussion: on } = latest.current;
    const version = await look(root, path);
    if (!isEditable(version)) {
      toast.info("This file can't be edited", { message: version.reason });
      return;
    }
    if (held.dirty) {
      toast.info('This file has unsaved edits', { message: 'Save or discard them, then apply the suggestion.' });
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
  }, [path, root, undo, write]);

  const apply = useCallback(() => {
    setWorking(true);
    // The model's draft is accepted first, by the path that accepts drafts: if that fails the reader is told, and nothing else happens.
    const accepted =
      comment.status === 'draft'
        ? accept.mutateAsync({ reviewId, commentIds: [comment.id] }).then(
            () => true,
            () => false,
          )
        : Promise.resolve(true);
    void accepted
      .then((go) => (go ? run() : undefined))
      .catch((error: unknown) => toast.error("Couldn't apply the suggestion", { message: failure(error) }))
      .finally(() => setWorking(false));
  }, [accept, comment.id, comment.status, reviewId, run]);

  return { apply, working };
}
