import { useMemo, useState } from 'react';

import { ChevronRight, Download, ShieldCheck, Trash2 } from 'lucide-react';

import {
  Button,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingsSection,
} from '@/components/ui';
import { useApi } from '@/contexts/ApiContext';
import {
  useHubAuditInfiniteQuery,
  useHubClientsQuery,
  useHubControlMutations,
  useHubStagingStatusQuery,
} from '@/features/hub/api/queries';
import { cn } from '@/lib/utils';
import { formatByteSize } from '@/shared/memory/formatters';
import { toast } from '@/stores/toastStore';

/** Every operation the Hub records, as named in both the filter and the table. */
const OPERATION_LABELS: Record<string, string> = {
  search: 'Search',
  read: 'Read source',
  recall: 'Recall memories',
  remember: 'Propose memory',
  revise: 'Propose change',
  withdraw_proposal: 'Withdraw proposal',
  import: 'Import document',
  blob_check: 'Check upload',
  blob_stage: 'Upload file',
  blob_download: 'Download file',
  list_documents: 'Sync document list',
  list_memory_sync: 'Sync memory list',
};

const operationLabel = (operation: string) =>
  OPERATION_LABELS[operation] ?? operation.replace(/_/g, ' ');

function LoadError({
  message,
  retrying,
  onRetry,
}: {
  message: string;
  retrying: boolean;
  onRetry: () => void;
}) {
  return (
    <div role="alert" className="py-3 text-center text-xs text-danger-fg">
      {message}
      <Button size="sm" variant="outline" className="ml-2" disabled={retrying} onClick={onRetry}>
        Retry
      </Button>
    </div>
  );
}

export function AuditActivitySection() {
  const api = useApi();
  const [clientId, setClientId] = useState<string>('all');
  const [operation, setOperation] = useState<string>('all');
  const [outcomeClass, setOutcomeClass] = useState<string>('all');
  const [exporting, setExporting] = useState(false);

  const clientsQuery = useHubClientsQuery();
  const stagingQuery = useHubStagingStatusQuery();
  const { sweepStagedBlobs } = useHubControlMutations();

  const filter = useMemo(
    () => ({
      clientId: clientId === 'all' ? null : clientId,
      operation: operation === 'all' ? null : operation,
      outcomeClass,
      pageSize: 50,
    }),
    [clientId, operation, outcomeClass],
  );
  const auditQuery = useHubAuditInfiniteQuery(filter);
  const entries = useMemo(
    () => auditQuery.data?.pages.flatMap((p) => p.entries) ?? [],
    [auditQuery.data],
  );

  const auditError = auditQuery.error && (
    <LoadError
      message={`Could not load the audit log: ${auditQuery.error.message}`}
      retrying={auditQuery.isFetching}
      onRetry={() =>
        void (auditQuery.isFetchNextPageError ? auditQuery.fetchNextPage() : auditQuery.refetch())
      }
    />
  );

  const handleExport = async () => {
    const exportFn = api.hubExportAuditJsonl;
    if (typeof exportFn !== 'function') return;
    setExporting(true);
    try {
      const res = await exportFn({ ...filter, cursor: null });
      if (!res.ok) throw new Error(res.error);
      if (res.data === null) return;
      toast.success(`Exported ${res.data} audit ${res.data === 1 ? 'entry' : 'entries'}`);
    } catch (error) {
      toast.error('Could not export audit log', {
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      setExporting(false);
    }
  };

  const handleSweep = async () => {
    try {
      const removed = await sweepStagedBlobs.mutateAsync();
      toast.success(
        removed === 0
          ? 'No expired staged uploads found'
          : `Cleaned ${removed} expired staged upload${removed === 1 ? '' : 's'}`,
      );
    } catch (error) {
      toast.error('Could not clean staged uploads', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  return (
    <div className="space-y-6">
      <SettingsSection
        title="Audit log"
        description="Metadata-only access log of every MCP and spoke request. Query text, tokens, and document contents are never recorded."
      >
        <div className="py-4">
          <div className="flex flex-wrap items-center justify-between gap-2 pb-2">
            <div className="flex flex-wrap items-center gap-2">
              <Select value={clientId} onValueChange={setClientId}>
                <SelectTrigger aria-label="Filter by client" className="h-8 w-40 text-xs">
                  <SelectValue placeholder="All clients" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">All clients</SelectItem>
                  {(clientsQuery.data ?? []).map((c) => (
                    <SelectItem key={c.id} value={c.id}>
                      {c.name}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>

              <Select value={operation} onValueChange={setOperation}>
                <SelectTrigger aria-label="Filter by operation" className="h-8 w-44 text-xs">
                  <SelectValue placeholder="All operations" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">All operations</SelectItem>
                  {Object.entries(OPERATION_LABELS).map(([op, label]) => (
                    <SelectItem key={op} value={op}>
                      {label}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>

              <Select value={outcomeClass} onValueChange={setOutcomeClass}>
                <SelectTrigger aria-label="Filter by outcome" className="h-8 w-32 text-xs">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">All outcomes</SelectItem>
                  <SelectItem value="ok">OK</SelectItem>
                  <SelectItem value="denied">Denied</SelectItem>
                  <SelectItem value="error">Errors</SelectItem>
                </SelectContent>
              </Select>
            </div>

            <Button
              size="sm"
              variant="outline"
              disabled={exporting}
              onClick={() => void handleExport()}
            >
              <Download className="mr-1.5 h-3.5 w-3.5" />
              Export JSONL
            </Button>
          </div>

          <div className="mb-2 flex items-center gap-1.5 text-xxs text-text-muted">
            <ShieldCheck className="h-3.5 w-3.5 text-[hsl(var(--success-fg))]" />
            <span>Metadata only — queries and content are never logged.</span>
          </div>

          {auditQuery.isPending ? (
            <p className="py-6 text-center text-xs text-text-muted">Loading audit log…</p>
          ) : entries.length === 0 ? (
            auditError || (
              <div className="rounded-xl border border-dashed border-border-subtle py-8 text-center text-xs text-text-muted">
                No matching audit entries yet.
              </div>
            )
          ) : (
            <>
              <div className="overflow-hidden rounded-xl border border-border-subtle bg-surface">
                <table className="w-full text-left text-xs">
                  <thead className="border-b border-border-subtle bg-surface-sunken/50 text-xxs uppercase tracking-wider text-text-tertiary">
                    <tr>
                      <th className="px-3 py-2 font-medium">Time</th>
                      <th className="px-3 py-2 font-medium">Client</th>
                      <th className="px-3 py-2 font-medium">Operation</th>
                      <th className="px-3 py-2 font-medium">Outcome</th>
                      <th className="px-3 py-2 text-right font-medium">Items</th>
                      <th className="px-3 py-2 text-right font-medium">Latency</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border-subtle tabular-nums">
                    {entries.map((entry) => {
                      const isOk = entry.outcome === 'ok';
                      const isDenied = entry.outcome.startsWith('denied:');
                      return (
                        <tr key={entry.id}>
                          <td className="px-3 py-2 text-text-muted" title={entry.at}>
                            {new Date(entry.at).toLocaleString()}
                          </td>
                          <td className="px-3 py-2 font-medium text-text-primary">
                            {entry.clientName ?? entry.clientId}
                          </td>
                          <td className="px-3 py-2 text-text-secondary">
                            {operationLabel(entry.operation)}
                          </td>
                          <td className="px-3 py-2">
                            <span
                              className={cn(
                                'rounded px-1.5 py-0.5 text-xxs font-medium',
                                isOk
                                  ? 'bg-[hsl(var(--success)/0.14)] text-[hsl(var(--success-fg))]'
                                  : isDenied
                                    ? 'bg-[hsl(var(--warning)/0.16)] text-[hsl(var(--warning-fg))]'
                                    : 'bg-[hsl(var(--danger)/0.14)] text-[hsl(var(--danger-fg))]',
                              )}
                            >
                              {entry.outcome}
                            </span>
                          </td>
                          <td className="px-3 py-2 text-right text-text-muted">
                            {entry.resultCount}
                          </td>
                          <td className="px-3 py-2 text-right text-text-muted">
                            {entry.latencyMs} ms
                          </td>
                        </tr>
                      );
                    })}
                  </tbody>
                </table>
              </div>

              {auditError}

              {auditQuery.hasNextPage && !auditQuery.isFetchNextPageError && (
                <div className="pt-2 text-center">
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={auditQuery.isFetchingNextPage}
                    onClick={() => void auditQuery.fetchNextPage()}
                  >
                    {auditQuery.isFetchingNextPage ? 'Loading more…' : 'Load older entries'}
                  </Button>
                </div>
              )}
            </>
          )}
        </div>
      </SettingsSection>

      {/* Collapsible staged uploads diagnostics */}
      <details className="group rounded-xl border border-border-subtle bg-surface-sunken/40 p-3.5">
        <summary className="flex cursor-pointer list-none items-center gap-1.5 text-xs font-medium text-text-secondary [&::-webkit-details-marker]:hidden">
          <ChevronRight className="h-3.5 w-3.5 transition-transform group-open:rotate-90" />
          Staged blob uploads
          {stagingQuery.error
            ? ' (could not check)'
            : stagingQuery.data
              ? ` (${stagingQuery.data.blobCount} files · ${formatByteSize(stagingQuery.data.totalBytes)})`
              : ''}
        </summary>
        {stagingQuery.error && (
          <div
            role="alert"
            className="mt-3 flex items-center justify-between gap-2 rounded-lg border border-danger-fg/30 bg-danger/10 px-3 py-2 text-xs text-danger-fg"
          >
            <span>Could not check staged uploads: {stagingQuery.error.message}</span>
            <Button size="sm" variant="outline" onClick={() => void stagingQuery.refetch()}>
              Retry
            </Button>
          </div>
        )}
        <div className="mt-3 flex items-center justify-between gap-3 border-t border-border-subtle pt-3 text-xs text-text-muted">
          <p>
            Unclaimed uploads older than 24 hours are swept automatically when the Hub runs.
          </p>
          <Button
            size="sm"
            variant="outline"
            disabled={sweepStagedBlobs.isPending}
            onClick={() => void handleSweep()}
          >
            <Trash2 className="mr-1.5 h-3.5 w-3.5" />
            Clean expired
          </Button>
        </div>
      </details>
    </div>
  );
}
