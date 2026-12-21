/**
 * Surfaces vault safety & error events as persistent toasts:
 * - `vault:write-error`: SQL commit succeeded, but markdown mirror failed.
 * - `vault:watcher-error`: filesystem watcher failed to start or encountered an error.
 * - `vault:rescan-blocked`: rescan safety guard paused mass deletions.
 * Mount once in App.tsx.
 */

import { useEffect } from 'react';

import { z } from 'zod';

import { toast, useToastStore } from '@/stores/toastStore';
import { TauriEventNames, EventSchemas, listenValidated } from '@/types/events';

import type { UnlistenFn } from '@tauri-apps/api/event';

const VAULT_WATCHER_ERROR_EVENT = 'vault:watcher-error';
const VAULT_RESCAN_BLOCKED_EVENT = 'vault:rescan-blocked';

const VaultWatcherErrorSchema = z.object({
  error: z.string(),
});

const VaultRescanBlockedSchema = z.object({
  reason: z.string(),
  candidates: z.number(),
  totalRows: z.number(),
});

export function useVaultWriteErrorListener(): void {
  useEffect(() => {
    const isMounted = { current: true };
    const unlisteners: UnlistenFn[] = [];
    let blockedToastId: string | null = null;

    const subscribe = async <T,>(
      eventName: string,
      schema: z.ZodType<T>,
      handler: (event: { payload: T }) => void,
    ): Promise<void> => {
      try {
        const handle = await listenValidated(
          eventName,
          schema,
          handler,
          (err) => {
            console.error(
              '[useVaultWriteErrorListener] payload validation failed:',
              err.format(),
            );
          },
        );

        if (!isMounted.current) {
          handle();
          return;
        }
        unlisteners.push(handle);
      } catch (err) {
        console.error('[useVaultWriteErrorListener] failed to subscribe:', err);
      }
    };

    void Promise.all([
      subscribe(
        TauriEventNames.Vault.WriteError,
        EventSchemas.Vault.WriteError,
        (event) => {
          const { target, error } = event.payload;
          // duration: 0 = persistent. Title is "saved-but-divergent"
          // so the user understands the SQL save worked.
          toast.error('Note saved, but vault mirror failed', {
            message: `${error}\n\nFile: ${target}`,
            duration: 0,
          });
        },
      ),
      subscribe(
        VAULT_WATCHER_ERROR_EVENT,
        VaultWatcherErrorSchema,
        (event) => {
          toast.error('Vault folder watcher error', {
            message: event.payload.error,
            duration: 0,
          });
        },
      ),
      subscribe(
        VAULT_RESCAN_BLOCKED_EVENT,
        VaultRescanBlockedSchema,
        (event) => {
          const { reason, candidates, totalRows } = event.payload;
          const message = `${reason} (${candidates} of ${totalRows} notes would be removed).`;
          // Every return to the window rescans, so the one on screen is updated.
          const { toasts, updateToast } = useToastStore.getState();
          if (blockedToastId && toasts.some((shown) => shown.id === blockedToastId)) {
            updateToast(blockedToastId, { message });
            return;
          }
          blockedToastId = toast.warning('Vault rescan paused deletions', { message, duration: 0 });
        },
      ),
    ]);

    return () => {
      isMounted.current = false;
      for (const unlisten of unlisteners) {
        unlisten();
      }
    };
  }, []);
}
