import { lazy, Suspense, useEffect, useState } from 'react';

import { useDownloadStore } from '@/features/model/stores/downloadStore';

const DownloadsDrawerContent = lazy(async () => ({
  default: (await import('./DownloadsDrawerContent')).DownloadsDrawerContent,
}));

/**
 * Slide-over panel listing every download the backend knows about.
 *
 * Keeps only the drawer-open subscription in the initial route bundle; the
 * Radix Dialog, rows, and progress UI load lazily on first open.
 *
 * Reads only from `useDownloadStore`; the single IPC subscription lives in
 * `useDownloadsListener`, mounted once at the App level. Mounting this component
 * more than once is therefore safe — it adds no listeners.
 */
export function DownloadsDrawer() {
  const isOpen = useDownloadStore((state) => state.isDrawerOpen);
  const [hasOpened, setHasOpened] = useState(isOpen);

  useEffect(() => {
    if (isOpen) setHasOpened(true);
  }, [isOpen]);

  if (!isOpen && !hasOpened) return null;

  return (
    <Suspense fallback={null}>
      <DownloadsDrawerContent />
    </Suspense>
  );
}
