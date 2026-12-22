import { useState } from 'react';

import { fileNameWithinModel } from '@/features/model/hooks/useDownloads';
import { cn } from '@/lib/utils';
import type { DownloadStatus } from '@/types/downloads';
import { formatRelativeDate } from '@/utils/formatters';
import { showErrorToast } from '@/utils/toast';

import { actionFor, type DownloadRowActions, type DownloadVerb, verbsFor } from './downloadActions';
import { basename, formatProgressBytes, formatTransfer, isActive, normalizePercentage, STATE_LABELS } from './downloadFormat';
import { DownloadProgressBar } from './DownloadProgressBar';
import { RowActions, RowError, RowMeta, StateIcon } from './DownloadRowParts';

interface DownloadRowProps {
  /**
   * The **store key**, not `download.id`. `useDownloadActions` resolves the
   * backend id from this key; for grouped model files the two differ
   * (`<model_id>:<filename>` vs. the backend row id).
   */
  storeKey: string;
  download: DownloadStatus;
  actions: DownloadRowActions;
  /** One of a model's files, listed under the model: named by its file, and tighter. */
  nested?: boolean;
}

function describe(download: DownloadStatus): string[] {
  switch (download.state) {
    case 'Downloading':
      return formatTransfer(download.bytes_per_second, download.eta_seconds);
    case 'Completed':
      return [formatRelativeDate(download.completed_at) ?? STATE_LABELS.Completed];
    default:
      return [STATE_LABELS[download.state]];
  }
}

export function DownloadRow({ storeKey, download, actions, nested = false }: DownloadRowProps) {
  const [busy, setBusy] = useState(false);
  const { state } = download;
  const live = isActive(state);
  // Under a model's own row the name is known, so a row says which of its files it is.
  const name = nested ? fileNameWithinModel(download) : download.model_name || basename(download.destination);

  const run = async (verb: DownloadVerb) => {
    setBusy(true);
    try {
      await actionFor(verb, actions)(storeKey);
    } catch (error) {
      showErrorToast(`Could not ${verb} download`, error);
    } finally {
      setBusy(false);
    }
  };

  return (
    <li className={cn('flex gap-3', nested ? 'py-2' : 'px-3.5 py-3')}>
      {!nested && <StateIcon state={state} />}
      <div className="min-w-0 flex-1">
        <div className="flex items-center justify-between gap-2">
          <p
            className={cn('truncate', nested ? 'text-xs text-text-secondary' : 'text-ui font-medium text-text-primary')}
            title={download.destination}
          >
            {name}
          </p>
          <RowActions verbs={verbsFor([state])} name={name} busy={busy} onAction={(verb) => void run(verb)} />
        </div>
        {(live || state === 'Failed') && (
          <div className="mt-1.5">
            <DownloadProgressBar
              percentage={normalizePercentage(download.percentage, download.bytes_downloaded, download.total_bytes)}
              state={state}
              label={`${name} download progress`}
            />
          </div>
        )}
        <RowMeta
          parts={describe(download)}
          amount={
            state === 'Completed'
              ? formatProgressBytes(download.total_bytes ?? download.bytes_downloaded, null)
              : formatProgressBytes(download.bytes_downloaded, download.total_bytes)
          }
        />
        {download.error_message && <RowError error={download.error_message} />}
      </div>
    </li>
  );
}
