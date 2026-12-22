import { useCallback } from 'react';

import { save } from '@tauri-apps/plugin-dialog';

/**
 * Wraps the native save dialog so Memory Hub view components do not depend on
 * `@tauri-apps/plugin-dialog` directly.
 */
export function useAuditExportDialog() {
  return useCallback(async (): Promise<string | null> => {
    const selected = await save({
      title: 'Export Memory Hub audit log',
      defaultPath: 'lattice-hub-audit.jsonl',
      filters: [{ name: 'JSON Lines', extensions: ['jsonl'] }],
    });
    return typeof selected === 'string' && selected.length > 0 ? selected : null;
  }, []);
}
