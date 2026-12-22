import { useId, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { ChevronRight } from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import { DOWNLOADS_QUERY_KEY } from '@/features/model/hooks/useDownloads';
import { completedAtMs } from '@/features/model/utils/downloadPhase';
import { cn } from '@/lib/utils';
import type { AggregatedDownload, DownloadStatus } from '@/types/downloads';
import { formatBytes, formatRelativeTime } from '@/utils/formatters';
import { showErrorToast } from '@/utils/toast';

import { actionFor, canApply, type DownloadRowActions, type DownloadVerb, targetsOf, verbsFor } from './downloadActions';
import { formatProgressBytes, formatTransfer, isActive, STATE_LABELS } from './downloadFormat';
import { DownloadProgressBar } from './DownloadProgressBar';
import { DownloadRow } from './DownloadRow';
import { RowActions, RowError, RowMeta, StateIcon } from './DownloadRowParts';

interface DownloadGroupProps {
  group: AggregatedDownload;
  actions: DownloadRowActions;
  storeKeyFor: (download: DownloadStatus) => string;
}

function describe(group: AggregatedDownload): string[] {
  if (group.state === 'Downloading') return formatTransfer(group.bytes_per_second, group.eta_seconds);
  if (group.state !== 'Completed') return [STATE_LABELS[group.state]];
  const completedAt = completedAtMs(group);
  return [completedAt === null ? STATE_LABELS.Completed : formatRelativeTime(new Date(completedAt))];
}

/** A model downloaded as several files: one row that acts on them all, and opens to each. */
export function DownloadGroup({ group, actions, storeKeyFor }: DownloadGroupProps) {
  const queryClient = useQueryClient();
  const [expanded, setExpanded] = useState(false);
  const [busy, setBusy] = useState(false);
  const [confirmingCancel, setConfirmingCancel] = useState(false);
  const filesId = useId();

  const { state, model_name: name, downloads: files } = group;
  const completed = files.filter((file) => file.state === 'Completed').length;
  // While the rest still runs, the model is not called failed; the file that did is still counted here.
  const failed = state === 'Failed' ? 0 : files.filter((file) => file.state === 'Failed').length;

  /** Each file in turn, re-checked first: acting on one can move the others on, or file them under another key. */
  const run = async (verb: DownloadVerb) => {
    const act = actionFor(verb, actions);
    const errors: unknown[] = [];
    setBusy(true);
    for (const file of targetsOf(verb, files)) {
      const rows = [...(queryClient.getQueryData<Map<string, DownloadStatus>>(DOWNLOADS_QUERY_KEY) ?? [])];
      const [key, now] = rows.find(([rowKey]) => rowKey === storeKeyFor(file)) ?? rows.find(([, row]) => row.id === file.id) ?? [];
      if (key === undefined || !now || !canApply(verb, now.state)) continue;
      try {
        await act(key);
      } catch (error) {
        errors.push(error);
      }
    }
    setBusy(false);
    if (errors.length > 0) showErrorToast(`Could not ${verb} ${errors.length === 1 ? 'download' : `${errors.length} files`}`, errors[0]);
  };

  const onAction = (verb: DownloadVerb) => {
    if (verb === 'cancel') setConfirmingCancel(true);
    else void run(verb);
  };

  return (
    <li>
      <div className="flex gap-3 px-3.5 py-3">
        <StateIcon state={state} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center justify-between gap-2">
            <button
              type="button"
              onClick={() => setExpanded((open) => !open)}
              aria-expanded={expanded}
              aria-controls={expanded ? filesId : undefined}
              className="group/toggle -my-1 flex min-w-0 flex-1 items-center gap-1.5 rounded-sm py-1 text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span className="truncate text-ui font-medium text-text-primary" title={name}>
                {name}
              </span>{' '}
              <span className="shrink-0 text-xs tabular-nums text-text-tertiary group-hover/toggle:text-text-primary">
                {completed}/{files.length} files
              </span>
              <ChevronRight
                className={cn(
                  'h-3.5 w-3.5 shrink-0 text-text-muted transition-transform duration-fast group-hover/toggle:text-text-primary motion-reduce:transition-none',
                  expanded && 'rotate-90',
                )}
                strokeWidth={1.75}
                aria-hidden="true"
              />
            </button>
            <RowActions verbs={verbsFor(files.map((file) => file.state))} name={name} busy={busy} onAction={onAction} />
          </div>
          {(isActive(state) || state === 'Failed') && (
            <div className="mt-1.5">
              <DownloadProgressBar percentage={group.percentage} state={state} label={`${name} download progress`} />
            </div>
          )}
          <RowMeta
            parts={failed > 0 ? [...describe(group), <span key="failed" className="text-danger-fg">{failed} failed</span>] : describe(group)}
            amount={
              state === 'Completed'
                ? formatBytes(group.total_bytes || group.bytes_downloaded, { decimals: 1 })
                : formatProgressBytes(group.bytes_downloaded, group.total_bytes)
            }
          />
          {group.error_message && <RowError error={group.error_message} />}
          {expanded && (
            <ul id={filesId} aria-label={`Files of ${name}`} className="mt-2.5 divide-y divide-border-subtle border-t border-border-subtle">
              {files.map((file) => (
                <DownloadRow key={storeKeyFor(file)} storeKey={storeKeyFor(file)} download={file} actions={actions} nested />
              ))}
            </ul>
          )}
        </div>
      </div>
      <ConfirmDialog
        isOpen={confirmingCancel}
        title={`Cancel ${name}?`}
        message="Unfinished files are stopped and what they have so far is discarded. Finished files stay."
        confirmLabel="Cancel download"
        cancelLabel="Keep download"
        variant="danger"
        onConfirm={() => {
          setConfirmingCancel(false);
          void run('cancel');
        }}
        onCancel={() => setConfirmingCancel(false)}
      />
    </li>
  );
}
