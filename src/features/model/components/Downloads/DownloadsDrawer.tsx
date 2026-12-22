import { useCallback, useMemo, useRef } from 'react';

import { AnimatePresence, motion } from 'framer-motion';
import { AlertTriangle, Download, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Dialog, DialogContent, DialogTitle } from '@/components/ui/dialog';
import { IconButton } from '@/components/ui/IconButton';
import { useAggregatedDownloads } from '@/features/model/hooks/useAggregatedDownloads';
import { useDownloadActions } from '@/features/model/hooks/useDownloads';
import { useDownloadState } from '@/features/model/hooks/useDownloadState';
import type { DownloadStatus } from '@/types/downloads';
import { showErrorToast } from '@/utils/toast';

import { formatProgressBytes, formatTransfer } from './downloadFormat';
import { DownloadGroup } from './DownloadGroup';
import { DownloadProgressBar } from './DownloadProgressBar';
import { DownloadRow } from './DownloadRow';
import { RowMeta } from './DownloadRowParts';
import { type DownloadEntry, progressOf, sectionsOf, toEntries } from './downloadSections';

import type { DownloadRowActions } from './downloadActions';

/**
 * Maps each `DownloadStatus` object back to the store key it is filed under.
 *
 * Actions must be dispatched with the **store key**, not `download.id` — for a
 * multi-file model download the key is `<model_id>:<filename>` while `id` may be
 * the backend row id. `useAggregatedDownloads` passes the same object references
 * through, so identity lookup is exact.
 */
function useStoreKeyLookup(
  downloads: Map<string, DownloadStatus>
): (download: DownloadStatus) => string {
  const lookup = useMemo(() => {
    const byIdentity = new Map<DownloadStatus, string>();
    for (const [key, value] of downloads) byIdentity.set(value, key);
    return byIdentity;
  }, [downloads]);

  return useCallback(
    (download: DownloadStatus) => lookup.get(download) ?? download.id,
    [lookup]
  );
}

/**
 * Everything running and queued taken together. With one download its own row
 * already says all of this, so it is shown from the second.
 */
function OverallProgress({ entries }: { entries: readonly DownloadEntry[] }) {
  const progress = progressOf(entries);
  const percentage = progress.percentage === null ? null : Math.floor(progress.percentage);
  const running = entries.some((entry) => entry.state === 'Downloading');

  return (
    <div className="border-b border-border-subtle bg-surface px-4 pb-3.5 pt-3">
      <div className="mb-2 flex items-baseline justify-between gap-3">
        <p className="text-ui font-medium text-text-primary">{entries.length} downloads {running ? 'in progress' : 'queued'}</p>
        {percentage !== null && <p className="text-ui font-medium tabular-nums text-text-primary">{percentage}%</p>}
      </div>
      <DownloadProgressBar percentage={progress.percentage} state={running ? 'Downloading' : 'Pending'} label="Progress of all downloads" />
      <RowMeta
        parts={running ? formatTransfer(progress.bytesPerSecond, progress.etaSeconds) : []}
        amount={formatProgressBytes(progress.bytesDownloaded, progress.totalBytes)}
      />
    </div>
  );
}

/**
 * Slide-over panel listing every download the backend knows about.
 *
 * Reads only from `useDownloadStore`; the single IPC subscription lives in
 * `useDownloadsListener`, mounted once at the App level. Mounting this component
 * more than once is therefore safe — it adds no listeners.
 */
export function DownloadsDrawer() {
  const {
    isDrawerOpen: isOpen,
    closeDrawer,
    downloadsMap: downloads,
    listenerError,
    setListenerError,
  } = useDownloadState();

  const {
    pauseDownload,
    resumeDownload,
    cancelDownload,
    retryDownload,
    removeDownload,
    clearCompletedDownloads,
  } = useDownloadActions();

  const actions = useMemo<DownloadRowActions>(
    () => ({ pauseDownload, resumeDownload, cancelDownload, retryDownload, removeDownload }),
    [pauseDownload, resumeDownload, cancelDownload, retryDownload, removeDownload]
  );

  const storeKeyFor = useStoreKeyLookup(downloads);
  const allDownloads = useMemo(() => Array.from(downloads.values()), [downloads]);
  const { aggregated, standalone } = useAggregatedDownloads(allDownloads);

  const sections = useMemo(() => sectionsOf(toEntries(aggregated, standalone)), [aggregated, standalone]);
  const inProgress = sections.find((section) => section.id === 'progress')?.entries ?? [];

  const hasCompleted = allDownloads.some((d) => d.state === 'Completed');

  const panelRef = useRef<HTMLDivElement | null>(null);

  const handleClearCompleted = useCallback(async () => {
    try {
      await clearCompletedDownloads();
    } catch (error) {
      showErrorToast('Could not clear completed downloads', error);
    }
  }, [clearCompletedDownloads]);

  // Escape and a click outside close it; focus goes to the panel on open and
  // back to whatever opened it on close.
  return (
    <Dialog open={isOpen} onOpenChange={(open) => { if (!open) closeDrawer(); }}>
      <AnimatePresence>
        {isOpen && (
          <DialogContent
            forceMount
            unstyled
            hideClose
            asChild
            aria-describedby={undefined}
            overlayClassName="overlay-fade fixed inset-0 z-40 bg-overlay"
            onOpenAutoFocus={(event) => { event.preventDefault(); panelRef.current?.focus(); }}
          >
            <motion.div
              ref={panelRef}
              tabIndex={-1}
              className="fixed right-0 top-0 z-50 flex h-full w-full max-w-[440px] flex-col border-l border-border-subtle bg-bg shadow-lg outline-hidden"
              initial={{ x: '100%' }}
              animate={{ x: 0 }}
              exit={{ x: '100%' }}
              transition={{ type: 'tween', duration: 0.2, ease: 'easeOut' }}
            >
              <header className="flex h-12 shrink-0 items-center gap-1 border-b border-border-subtle pl-4 pr-2.5">
                <DialogTitle asChild>
                  <h2 className="flex-1 font-sans text-sm font-semibold tracking-[-0.01em] text-text-primary">
                    Downloads
                  </h2>
                </DialogTitle>
                {hasCompleted && (
                  <Button variant="ghost" size="sm" onClick={() => void handleClearCompleted()}>
                    Clear completed
                  </Button>
                )}
                <IconButton label="Close downloads" tooltip="Close" onClick={closeDrawer}>
                  <X strokeWidth={1.75} />
                </IconButton>
              </header>

              {listenerError && (
                <div role="alert" className="flex items-start gap-2.5 border-b border-border-subtle bg-danger-muted px-4 py-2.5">
                  <AlertTriangle className="mt-px h-4 w-4 shrink-0 text-danger-fg" strokeWidth={1.75} aria-hidden="true" />
                  <p className="min-w-0 flex-1 wrap-break-word text-xs leading-relaxed text-text-primary">{listenerError}</p>
                  <IconButton
                    label="Dismiss download error"
                    tooltip="Dismiss"
                    onClick={() => setListenerError(null)}
                    className="-my-1 -mr-1.5"
                  >
                    <X strokeWidth={1.75} />
                  </IconButton>
                </div>
              )}

              {inProgress.length > 1 && <OverallProgress entries={inProgress} />}

              <div className="min-h-0 flex-1 overflow-y-auto px-4 pb-6">
                {sections.length === 0 ? (
                  <div className="flex h-full flex-col items-center justify-center px-6 text-center">
                    <span className="flex h-10 w-10 items-center justify-center rounded-lg bg-surface-sunken text-text-tertiary">
                      <Download className="h-[18px] w-[18px]" strokeWidth={1.6} aria-hidden="true" />
                    </span>
                    <p className="mt-3 text-sm font-medium text-text-primary">No downloads</p>
                    <p className="mt-1 text-xs text-text-tertiary">Models you download will appear here.</p>
                  </div>
                ) : (
                  sections.map(({ id, title, entries }) => (
                    <section key={id} aria-label={title} className="pt-4">
                      <h3 className="mb-1.5 flex items-baseline gap-1.5 text-xs font-medium text-text-secondary">
                        {title}
                        <span className="font-normal tabular-nums text-text-tertiary">{entries.length}</span>
                      </h3>
                      <ul className="divide-y divide-border-subtle overflow-hidden rounded-lg border border-border-subtle bg-surface">
                        {entries.map((entry) =>
                          entry.kind === 'group' ? (
                            <DownloadGroup key={entry.group.model_id} group={entry.group} actions={actions} storeKeyFor={storeKeyFor} />
                          ) : (
                            <DownloadRow
                              key={storeKeyFor(entry.download)}
                              storeKey={storeKeyFor(entry.download)}
                              download={entry.download}
                              actions={actions}
                            />
                          )
                        )}
                      </ul>
                    </section>
                  ))
                )}
              </div>
            </motion.div>
          </DialogContent>
        )}
      </AnimatePresence>
    </Dialog>
  );
}
