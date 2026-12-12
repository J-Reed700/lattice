import { useCallback, useMemo, useState } from 'react';

import { skipToken, useQuery, useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { unwrapApiResult } from '@/types/api/result';

import { saveFile } from './saveFile';
import { whyNotEditable } from '../model/editability';
import { bufferKey, useBufferStore } from '../stores/bufferStore';

import type { FileVersion, NotEditable, SaveResult } from '../model/types';

export const fileEditKeys = {
  /** One read per editing session, under a key of its own, so a session never starts from an older read. */
  version: (root: string, path: string, session: number) => ['file-edit', 'version', root, path, session] as const,
};

/** Sessions are numbered across the whole app, so no session ever shares a cached read with an earlier one, whichever component began it. */
let sessions = 0;
const nextSession = () => {
  sessions += 1;
  return sessions;
};

function versionOf(root: string, path: string, file: Wire.ExplorerFileDto): FileVersion | NotEditable {
  const reason = whyNotEditable(file);
  if (reason !== null) return { reason };
  // `whyNotEditable` is null only for a file with both; the check is for the types.
  if (file.text === null || !file.fingerprint) return { reason: "This file's text couldn't be read." };
  return { root, path, text: file.text, fingerprint: file.fingerprint };
}

/**
 * The file on disk as an editor can start from it: its text and the
 * fingerprint a save will carry, or why it cannot be edited. Idle until
 * `enabled`. Each time editing begins the file is read afresh, and that read
 * stays the session's version until `refetch` is asked for: the disk moving on
 * under an edit is what a save's fingerprint is for, so it is not followed.
 * `version` is `undefined` (and `isPending` true) until the fresh read is back.
 */
export function useFileForEdit(
  root: string | null,
  path: string | null,
  enabled: boolean,
): { version: FileVersion | NotEditable | undefined; isPending: boolean; refetch: () => void } {
  const api = useApi();
  const active = enabled && Boolean(root) && Boolean(path);
  // A new session when editing begins: adjusted during render, so no render ever
  // sees the last session's read as this one's.
  // A session that is on from the first render has its number from the start: a first render under a
  // placeholder key would send a read whose answer no one is waiting for.
  const [session, setSession] = useState(() => (active ? nextSession() : 0));
  const [wasActive, setWasActive] = useState(active);
  // The render that notices editing turned on still holds the last session's key: what it read
  // then must not be shown as where this session starts.
  const switching = active !== wasActive;
  if (switching) {
    setWasActive(active);
    if (active) setSession(nextSession());
  }

  const query = useQuery({
    queryKey: fileEditKeys.version(root ?? '', path ?? '', session),
    queryFn: active && root && path ? async () => unwrapApiResult(await api.explorerReadFile(root, path)) : skipToken,
    staleTime: Infinity,
    gcTime: 10_000,
    retry: false,
  });

  const { data, error, refetch: refetchQuery } = query;
  const version = useMemo<FileVersion | NotEditable | undefined>(() => {
    if (!active || switching || !root || !path) return undefined;
    if (data) return versionOf(root, path, data);
    return error ? { reason: error.message } : undefined;
  }, [active, data, error, path, root, switching]);
  const refetch = useCallback(() => {
    if (active) void refetchQuery();
  }, [active, refetchQuery]);

  return { version, isPending: active && version === undefined, refetch };
}

/**
 * Saves a file's text against the version the editor started from. When the
 * file changed on disk since, the person is asked what to do (the conflict
 * dialog, mounted once at the app root) and the promise settles when they
 * choose. A save that fails is toasted with the reason and settles as
 * `cancelled`; it never rejects, so a caller has one thing to handle.
 * `saving` says whether a file's save is in flight. `from` is the fingerprint of
 * the disk version a write that is not the buffer's own was made from (a
 * suggestion applied to the file as it was read): see `saveFile`.
 */
export function useSaveFile(): {
  save: (root: string, path: string, text: string, from?: string) => Promise<SaveResult>;
  saving: (root: string, path: string) => boolean;
} {
  const api = useApi();
  const queryClient = useQueryClient();
  const inFlight = useBufferStore((state) => state.saving);
  const save = useCallback(
    (root: string, path: string, text: string, from?: string) => saveFile({ api, queryClient }, root, path, text, from),
    [api, queryClient],
  );
  const saving = useCallback((root: string, path: string) => inFlight[bufferKey(root, path)] === true, [inFlight]);
  return useMemo(() => ({ save, saving }), [save, saving]);
}
