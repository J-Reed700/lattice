import { useCallback, useState } from 'react';

import { open } from '@tauri-apps/plugin-dialog';

/**
 * Native directory picker behind a hook boundary so view components never
 * depend on `@tauri-apps/plugin-dialog` directly.
 */
export function usePickDirectoryDialog() {
  const [isPicking, setIsPicking] = useState(false);

  const pickDirectory = useCallback(async (title: string): Promise<string | null> => {
    setIsPicking(true);
    try {
      const selected = await open({
        directory: true,
        multiple: false,
        title,
      });
      return typeof selected === 'string' && selected.trim().length > 0 ? selected : null;
    } finally {
      setIsPicking(false);
    }
  }, []);

  return { isPicking, pickDirectory };
}
