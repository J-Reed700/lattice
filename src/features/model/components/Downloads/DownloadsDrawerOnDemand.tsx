import { lazy, Suspense, useState } from 'react';

import { useDownloadStore } from '@/features/model/stores/downloadStore';

const DownloadsDrawer = lazy(async () => ({
  default: (await import('./DownloadsDrawer')).DownloadsDrawer,
}));

/**
 * The downloads drawer as the app shell mounts it: its code loads the first
 * time it opens, since the first screen never shows it. It stays mounted from
 * then on, so it can animate away as well as in.
 */
export function DownloadsDrawerOnDemand() {
  const isOpen = useDownloadStore((state) => state.isDrawerOpen);
  const [wasOpened, setWasOpened] = useState(isOpen);
  if (isOpen && !wasOpened) setWasOpened(true);

  return wasOpened ? (
    <Suspense fallback={null}>
      <DownloadsDrawer />
    </Suspense>
  ) : null;
}
