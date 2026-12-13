/**
 * Belt-and-suspenders safety net for dropped fs-watcher events.
 * Triggers `rescan_vault` on window focus, throttled to 2s.
 * Mount once in App.tsx.
 */

import { useEffect } from 'react';

import { useQueryClient } from '@tanstack/react-query';

import { useApi } from '@/contexts/ApiContext';
import { WORKSPACE_NOTES_QUERY_KEY } from '@/lib/queryClient';
import { toast } from '@/stores/toastStore';

import { useVaultImportStore } from '../stores/vaultImportStore';

const RESCAN_THROTTLE_MS = 2000;

export function useVaultFocusRescan(): void {
  const api = useApi();
  const queryClient = useQueryClient();
  useEffect(() => {
    let mounted = true;
    let unlisten: (() => void) | null = null;
    let lastRescanAt = 0;

    const triggerRescan = async () => {
      const now = Date.now();
      if (now - lastRescanAt < RESCAN_THROTTLE_MS) {
        return;
      }
      lastRescanAt = now;

      const result = await api.rescanVault();
      if (!result.ok) {
        console.warn('[useVaultFocusRescan] rescan failed:', result.error);
        return;
      }
      const { imported, deleted } = result.data;
      if (imported > 0 || deleted > 0) {
        // Bump the same counter the per-event watcher uses; consumers
        // only care that it ticked.
        const bump = useVaultImportStore.getState().bump;
        bump('');
        void queryClient.invalidateQueries({ queryKey: WORKSPACE_NOTES_QUERY_KEY });

        const parts: string[] = [];
        if (imported > 0) {
          parts.push(`re-imported ${imported}`);
        }
        if (deleted > 0) {
          parts.push(`synced ${deleted} deletion${deleted === 1 ? '' : 's'}`);
        }
        const total = imported + deleted;
        toast.info(`Vault sync: ${parts.join(', ')} note${total === 1 ? '' : 's'}`);
      }
    };

    void (async () => {
      try {
        const { getCurrentWindow } = await import('@tauri-apps/api/window');
        if (!mounted) return;
        const window = getCurrentWindow();
        const handle = await window.onFocusChanged(({ payload: focused }) => {
          if (!mounted || !focused) return;
          // Native focus can restore a minimized webview without producing a
          // DOM resize/visibility event. Consumers with measured layout state
          // use this signal to refresh after the window is visible again.
          globalThis.window.dispatchEvent(new Event('lattice:window-focused'));
          void triggerRescan();
        });
        if (!mounted) {
          handle();
          return;
        }
        unlisten = handle;
      } catch (err) {
        console.error('[useVaultFocusRescan] failed to subscribe to focus events:', err);
      }
    })();

    return () => {
      mounted = false;
      unlisten?.();
    };
  }, [api, queryClient]);
}
