import type { ApiClient } from '@/lib/api';
import { folderFileKey } from '@/shared/files/folderFileKeys';
import { toast } from '@/stores/toastStore';
import { unwrapApiResult } from '@/types/api/result';

import { fileNameOf } from '../model/lineText';
import { bufferKey, useBufferStore } from '../stores/bufferStore';
import { askConflict } from '../stores/dialogStore';

import type { SaveResult } from '../model/types';
import type { QueryClient } from '@tanstack/react-query';

interface Environment {
  api: ApiClient;
  queryClient: QueryClient;
}

const CANCELLED: SaveResult = { kind: 'cancelled' };

/** The last save of each file still running, so the next one starts when it is done. */
const inFlight = new Map<string, Promise<SaveResult>>();

/**
 * Saves `text` as the file at `path`. A file saves one at a time: a second
 * save waits for the first, then goes against the version the first wrote, so
 * pressing the key twice cannot make a conflict with oneself.
 */
export function saveFile(environment: Environment, root: string, path: string, text: string): Promise<SaveResult> {
  const key = bufferKey(root, path);
  const result = (inFlight.get(key) ?? Promise.resolve(CANCELLED)).then(() => attempt(environment, root, path, text));
  inFlight.set(key, result);
  void result.finally(() => {
    if (inFlight.get(key) === result) inFlight.delete(key);
  });
  return result;
}

async function attempt({ api, queryClient }: Environment, root: string, path: string, text: string): Promise<SaveResult> {
  const buffers = useBufferStore.getState();
  // The editor's text may be ahead of the buffer's (callers debounce), and it is the text being saved.
  buffers.change(root, path, text);
  const buffer = useBufferStore.getState().buffers[bufferKey(root, path)];
  if (!buffer) {
    toast.error(`Couldn't save ${fileNameOf(path)}`, { message: 'The file is not open for editing.' });
    return CANCELLED;
  }

  buffers.setSaving(root, path, true);
  const refreshReaders = () => void queryClient.invalidateQueries({ queryKey: folderFileKey(root, path) });
  try {
    let expected = buffer.baseFingerprint;
    let sending = text;
    for (;;) {
      const outcome = unwrapApiResult(await api.explorerSaveFile(root, path, expected, sending));
      if (outcome.kind === 'saved') {
        const after = useBufferStore.getState();
        // A merge the person saved is now the file, and what the editors show.
        if (sending === text) after.saved(root, path, { text, fingerprint: outcome.fingerprint });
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
