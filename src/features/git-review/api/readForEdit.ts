import { useCallback } from 'react';

import { useApi } from '@/contexts/ApiContext';
import { whyNotEditable, type FileVersion, type NotEditable } from '@/features/file-edit';
import type { ApiClient } from '@/lib/api';
import { unwrapApiResult } from '@/types/api/result';

/**
 * The file on disk as an editor can start from it, read now (design §12.13):
 * its text and the fingerprint a save carries, or why it cannot be edited. The
 * shared feature reads a file as a subscription that holds its answer for a
 * session of editing; applying a suggestion is one act that must start from
 * what is on disk at that moment, so it asks once, here, in the same words.
 */
export async function readForEdit(api: ApiClient, root: string, path: string): Promise<FileVersion | NotEditable> {
  const file = unwrapApiResult(await api.explorerReadFile(root, path));
  const reason = whyNotEditable(file);
  if (reason !== null) return { reason };
  if (file.text === null || !file.fingerprint) return { reason: "This file's text couldn't be read." };
  return { root, path, text: file.text, fingerprint: file.fingerprint };
}

/** `readForEdit` through the app's backend. */
export function useReadForEdit(): (root: string, path: string) => Promise<FileVersion | NotEditable> {
  const api = useApi();
  return useCallback((root, path) => readForEdit(api, root, path), [api]);
}
