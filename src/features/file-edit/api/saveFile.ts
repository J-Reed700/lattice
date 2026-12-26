import type { ApiClient } from '@/lib/api';
import { folderFileKey } from '@/shared/files/folderFileKeys';
import { corpusKeys } from '@/shared/queryKeys/corpusKeys';
import { toast } from '@/stores/toastStore';
import { unwrapApiResult } from '@/types/api/result';

import { fileNameOf, toEditorText } from '../model/lineText';
import { bufferKey, useBufferStore } from '../stores/bufferStore';
import { askConflict } from '../stores/dialogStore';

import type { SaveResult } from '../model/types';
import type { QueryClient } from '@tanstack/react-query';

interface Environment {
  api: ApiClient;
  queryClient: QueryClient;
}

const CANCELLED: SaveResult = { kind: 'cancelled' };

/** What is queued to save one file. */
interface Line {
  /** The save asked for last, running or waiting: the next one starts when it is done. */
  last: Promise<SaveResult>;
  /** A save of the buffer's own text that has not begun. Asking for another joins it, so a file never has two of them waiting. */
  waiting: Promise<SaveResult> | null;
}

/** The files with a save running or waiting, by buffer key. */
const lines = new Map<string, Line>();

/** Notes `result` as the save asked for last, and forgets the file once nothing is left behind it. */
function track(key: string, result: Promise<SaveResult>): void {
  const line = lines.get(key) ?? { last: result, waiting: null };
  line.last = result;
  lines.set(key, line);
  void result.finally(() => {
    if (lines.get(key)?.last === result) lines.delete(key);
  });
}

/**
 * Saves `text` as the file at `path`. A file saves one at a time, and a save
 * that is asked for while another runs is of the buffer's text when its turn
 * comes, not of the text it was asked with: what was typed since is in the
 * buffer, and a copy taken earlier would put it back. Several asked for in
 * that time are one save. It is not made if the one before it was stopped (the
 * person cancelled, or it failed) or the text under the editor was replaced
 * meanwhile (the disk's version was taken, a merge was saved): what was asked
 * for is gone.
 *
 * `from` is for a write that is not the buffer's own: the fingerprint of the
 * disk version `text` was made from, as a suggestion is made from the file as
 * it was read. The save is against that version, so a disk that moved since is a
 * conflict, not something to write over, and the write is its own, never joined
 * to another. Its text did not come from an editor, so once it is saved it is
 * what the editors show, as a merge the person saved is.
 */
export function saveFile(environment: Environment, root: string, path: string, text: string, from?: string): Promise<SaveResult> {
  const key = bufferKey(root, path);
  const asked = toEditorText(text);
  const line = lines.get(key);

  // Begun now, not a tick later: whatever is asked for after it finds its text in the buffer.
  if (line === undefined) {
    const result = attempt(environment, root, path, asked, from);
    track(key, result);
    return result;
  }
  if (from !== undefined) {
    const result = line.last.then(() => attempt(environment, root, path, asked, from));
    track(key, result);
    return result;
  }

  // The editor's text may be ahead of the buffer's (callers debounce), and it is what is asked to be saved.
  useBufferStore.getState().change(root, path, asked);
  if (line.waiting !== null) return line.waiting;
  const epoch = useBufferStore.getState().buffers[key]?.epoch;
  const result = line.last.then((before) => {
    line.waiting = null;
    return runWaiting(environment, root, path, before, epoch);
  });
  line.waiting = result;
  track(key, result);
  return result;
}

/** The save that was waiting for the one before it, which ended as `before`. `epoch` is the buffer's when it was asked for. */
async function runWaiting(
  environment: Environment,
  root: string,
  path: string,
  before: SaveResult,
  epoch: number | undefined,
): Promise<SaveResult> {
  if (before.kind !== 'saved') return CANCELLED;
  const buffer = useBufferStore.getState().buffers[bufferKey(root, path)];
  if (!buffer || buffer.epoch !== epoch) return CANCELLED;
  // Nothing was typed since the save before it, which is then this one too.
  if (buffer.draft === null) return { kind: 'saved', fingerprint: buffer.baseFingerprint };
  return attempt(environment, root, path, buffer.draft);
}

async function attempt(
  { api, queryClient }: Environment,
  root: string,
  path: string,
  text: string,
  from?: string,
): Promise<SaveResult> {
  const buffers = useBufferStore.getState();
  // The editor's text may be ahead of the buffer's (callers debounce), and it is the text being saved.
  buffers.change(root, path, text);
  const buffer = useBufferStore.getState().buffers[bufferKey(root, path)];
  if (!buffer) {
    toast.error(`Couldn't save ${fileNameOf(path)}`, { message: 'The file is not open for editing.' });
    return CANCELLED;
  }

  buffers.setSaving(root, path, true);
  const refreshReaders = () => {
    void queryClient.invalidateQueries({ queryKey: folderFileKey(root, path) });
    void queryClient.invalidateQueries({ queryKey: corpusKeys.all });
  };
  try {
    let expected = from ?? buffer.baseFingerprint;
    let sending = text;
    for (;;) {
      const outcome = unwrapApiResult(await api.explorerSaveFile(root, path, expected, sending));
      if (outcome.kind === 'saved') {
        const after = useBufferStore.getState();
        // Text that is not the editor's own (a merge the person saved, a write made from a disk version) is now the
        // file, and what the editors show.
        if (sending === text && from === undefined) after.saved(root, path, { text, fingerprint: outcome.fingerprint });
        else after.adopt(root, path, { text: sending, fingerprint: outcome.fingerprint });
        refreshReaders();
        return { kind: 'saved', fingerprint: outcome.fingerprint };
      }

      const disk = { text: outcome.text, fingerprint: outcome.fingerprint };
      const choice = await askConflict({ root, path, mine: sending, disk });
      if (choice.kind === 'cancel') return CANCELLED;
      if (choice.kind === 'use-disk') {
        useBufferStore.getState().adopt(root, path, disk);
        refreshReaders();
        return CANCELLED;
      }
      // Either way the save goes again, now against what the disk holds. It can
      // meet another change, and then the person is asked again.
      expected = disk.fingerprint;
      if (choice.kind === 'save-merged') sending = choice.text;
    }
  } catch (error) {
    toast.error(`Couldn't save ${fileNameOf(path)}`, { message: error instanceof Error ? error.message : String(error) });
    return CANCELLED;
  } finally {
    useBufferStore.getState().setSaving(root, path, false);
  }
}
