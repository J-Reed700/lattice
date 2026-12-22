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
import { useAuditExportDialog } from '@/features/hub/hooks/useAuditExportDialog';
import { formatByteSize } from '@/features/memory/model/formatters';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

export function AuditActivitySection() {
  const api = useApi();
  const pickExportPath = useAuditExportDialog();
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

  const handleExport = async () => {
    const exportFn = api.hubExportAuditJsonl;
    if (typeof exportFn !== 'function') return;
    setExporting(true);
    try {
      const outputPath = await pickExportPath();
      if (!outputPath) return;
      const res = await exportFn(outputPath, { ...filter, cursor: null });
      if (!res.ok) throw new Error(res.error);
      toast.success(`Exported ${res.data} audit entries`);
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
                <SelectTrigger aria-label="Filter by operation" className="h-8 w-36 text-xs">
                  <SelectValue placeholder="All operations" />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="all">All operations</SelectItem>
                  {['search', 'read', 'recall', 'remember', 'revise', 'import'].map((op) => (
                    <SelectItem key={op} value={op}>
                      {op}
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
            <div className="rounded-xl border border-dashed border-border-subtle py-8 text-center text-xs text-text-muted">
              No matching audit entries yet.
            </div>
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
                          <td className="px-3 py-2 text-text-muted">
                            {entry.at.replace('T', ' ').slice(0, 19)}
                          </td>
                          <td className="px-3 py-2 font-medium text-text-primary">
                            {entry.clientName ?? entry.clientId}
                          </td>
                          <td className="px-3 py-2 font-mono text-xxs text-text-secondary">
                            {entry.operation}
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

              {auditQuery.hasNextPage && (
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
          Staged blob uploads ({stagingQuery.data?.blobCount ?? 0} files ·{' '}
          {formatByteSize(stagingQuery.data?.totalBytes ?? 0)})
        </summary>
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
