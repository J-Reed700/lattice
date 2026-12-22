/**
 * The three snapshot commands, unwrapped.
 *
 * A failed command throws, so TanStack Query and the mutation see an error
 * rather than a result object the caller has to remember to check.
 */

import type { WebPageSnapshotDto as BindingsSnapshotDto } from '@/lib/bindings';
import { apiCall } from '@/shared/ipc/transport';
import { unwrapApiResult } from '@/types/api/result';

export type WebPageSnapshotDto = BindingsSnapshotDto & { readerText?: string | null };
export type { WebPageSnapshotStatus } from '@/lib/bindings';

/** The frozen copy of `url` in this conversation, or null when there is none. */
export async function getWebPageSnapshot(
  conversationId: string,
  url: string,
): Promise<WebPageSnapshotDto | null> {
  return unwrapApiResult(await apiCall('get_web_page_snapshot', { conversationId, url }));
}

/** Ensure a capture exists, or retry a failed one. Returns the row as it now stands. */
export async function captureWebPageSnapshot(
  conversationId: string,
  url: string,
): Promise<WebPageSnapshotDto> {
  return unwrapApiResult(await apiCall('capture_web_page_snapshot', { conversationId, url }));
}

/** Every frozen copy in the conversation, for "Open frozen copy". */
export async function listWebPageSnapshots(conversationId: string): Promise<WebPageSnapshotDto[]> {
  return unwrapApiResult(await apiCall('list_web_page_snapshots', { conversationId }));
}
