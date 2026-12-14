import { useCallback, useState } from 'react';

import { useApi } from '@/contexts/ApiContext';
import { toast } from '@/stores/toastStore';

/**
 * Native file/folder pickers and text-file loader for Review dialogs, keeping
 * views free of direct native plugin or raw client calls.
 */
export function useFilePickers() {
  const api = useApi();
  const [picking, setPicking] = useState(false);

  const pickFile = useCallback(async (): Promise<string | null> => {
    setPicking(true);
    try {
      return await api.selectFile();
    } finally {
      setPicking(false);
    }
  }, [api]);

  const pickFolder = useCallback(async (): Promise<string | null> => {
    setPicking(true);
    try {
      return await api.selectFolder();
    } finally {
      setPicking(false);
    }
  }, [api]);

  const readRubricFile = useCallback(async (): Promise<string | null> => {
    setPicking(true);
    try {
      const path = await api.selectFile();
      if (!path) return null;
      const result = await api.gitReviewReadRubricFile(path);
      if (!result.ok) {
        toast.error("Couldn't read that file", { message: result.error });
        return null;
      }
      return result.data;
    } finally {
      setPicking(false);
    }
  }, [api]);

  return { pickFile, pickFolder, readRubricFile, picking };
}
