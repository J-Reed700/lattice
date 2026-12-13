import {
  AlertTriangle,
  CheckCircle2,
  Cpu,
  Database,
  RefreshCw,
  RotateCcw,
  Server,
  Sparkles,
  Wrench,
  XCircle,
} from 'lucide-react';

import { Button, SettingsSection } from '@/components/ui';
import type { DiagnosticSeverity, LocalAiDiagnostics } from '@/lib/bindings';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

import { useLocalAiDiagnostics } from '../hooks/useLocalAiDiagnostics';

const SEVERITY_BADGE: Record<
  DiagnosticSeverity,
  { label: string; className: string }
> = {
  ok: {
    label: 'Ready',
    className: 'bg-accent-muted text-accent border-accent/20',
  },
  warning: {
    label: 'Attention',
    className: 'bg-surface-raised text-text-primary border-border-strong',
  },
  error: {
    label: 'Issue',
    className: 'bg-danger-muted text-danger-fg border-danger-fg/20',
  },
  unconfigured: {
    label: 'Not set',
    className: 'bg-surface-raised text-text-muted border-border-subtle',
  },
};

function SeverityIcon({ status }: { status: DiagnosticSeverity }) {
  switch (status) {
    case 'ok':
      return <CheckCircle2 className="h-3.5 w-3.5 shrink-0 text-accent" aria-hidden="true" />;
    case 'error':
      return <XCircle className="h-3.5 w-3.5 shrink-0 text-danger-fg" aria-hidden="true" />;
    case 'warning':
    case 'unconfigured':
      return <AlertTriangle className="h-3.5 w-3.5 shrink-0 text-text-secondary" aria-hidden="true" />;
  }
}

function overallBadge(status: LocalAiDiagnostics['overallStatus']) {
  switch (status) {
    case 'healthy':
      return {
        label: 'Healthy',
        className: 'bg-accent-muted text-accent border-accent/25',
      };
    case 'action_required':
      return {
        label: 'Action required',
        className: 'bg-danger-muted text-danger-fg border-danger-fg/25',
      };
    default:
      return {
        label: 'Degraded',
        className: 'bg-surface-raised text-text-primary border-border-strong',
      };
  }
}

function StatusPill({ status }: { status: DiagnosticSeverity }) {
  const badge = SEVERITY_BADGE[status];
  return (
    <span
      className={cn(
        'inline-flex items-center gap-1 rounded-full border px-2 py-0.5 text-[11px] font-medium',
        badge.className,
      )}
    >
      <SeverityIcon status={status} />
      {badge.label}
    </span>
  );
}

function ActionableFix({ fix }: { fix: string | null }) {
  if (!fix) return null;
  return (
    <p className="mt-2 rounded-lg border border-border-subtle bg-surface-sunken/70 px-3 py-2 text-xs leading-relaxed text-text-secondary">
      <strong className="font-medium text-text-primary">Suggested fix:</strong> {fix}
    </p>
  );
}

export function LocalAiDiagnosticsPanel() {
  const {
    report,
    isLoading,
    isFetching,
    error,
    recheck,
    reconnect,
    isReconnecting,
    reconnectError,
  } = useLocalAiDiagnostics();

  const handleReconnect = async () => {
    try {
      const fresh = await reconnect();
      if (fresh.overallStatus === 'healthy') {
        toast.success('Local AI reconnected and ready');
      } else {
        toast.info('Reconnect complete', {
          message: 'Review the diagnostics below for any remaining items.',
        });
      }
    } catch (err) {
      toast.error('Reconnect & Reload failed', {
        message: err instanceof Error ? err.message : String(err),
      });
    }
  };

  const overall = report ? overallBadge(report.overallStatus) : null;

  return (
    <div className="mb-8" data-testid="local-ai-diagnostics">
      <SettingsSection
        title="Local AI Doctor"
        description="Live runtime health for hardware acceleration, llama-server sidecar, chat & embedding servers, and vector index compatibility. Recovery runs live with zero restart."
        actions={
          <div className="flex flex-wrap items-center gap-2">
            {overall ? (
              <span
                className={cn(
                  'inline-flex items-center rounded-full border px-2.5 py-0.5 text-xs font-medium',
                  overall.className,
                )}
              >
                {overall.label}
              </span>
            ) : null}
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={isFetching || isReconnecting}
              onClick={() => void recheck()}
            >
              <RefreshCw
                className={cn('mr-1.5 h-3.5 w-3.5', isFetching && 'animate-spin')}
                aria-hidden="true"
              />
              Re-check
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={isReconnecting || isFetching}
              onClick={() => void handleReconnect()}
            >
              <RotateCcw
                className={cn('mr-1.5 h-3.5 w-3.5', isReconnecting && 'animate-spin')}
                aria-hidden="true"
              />
              {isReconnecting ? 'Reconnecting…' : 'Reconnect & Reload'}
            </Button>
          </div>
        }
      >
        {isLoading ? (
          <div className="py-4 text-sm text-text-muted">Running Local AI diagnostics…</div>
        ) : error ? (
          <div className="rounded-xl border border-danger-fg/20 bg-danger-muted/40 p-4 text-sm text-danger-fg">
            Could not run Local AI diagnostics: {error}
          </div>
        ) : !report ? null : (
          <div className="grid gap-3 py-3 sm:grid-cols-2">
            {/* 1. Hardware & Quantization Tier */}
            <div className="rounded-xl border border-border-subtle bg-surface p-4">
              <div className="flex items-start justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Cpu className="h-4 w-4 text-text-muted" aria-hidden="true" />
                  <h3 className="text-sm font-medium text-text-primary">Hardware & Acceleration</h3>
                </div>
                <span className="rounded-full border border-border-subtle bg-surface-raised px-2 py-0.5 text-[11px] font-medium text-text-primary">
                  {report.hardware.accelerationBackend}
                </span>
              </div>
              <dl className="mt-3 space-y-1 text-xs text-text-secondary">
                <div className="flex justify-between gap-2">
                  <dt className="text-text-muted">System</dt>
                  <dd className="text-right text-text-primary">
                    {report.hardware.platform} · {report.hardware.cpuArchitecture}
                    {report.hardware.appleSilicon ? ' (Apple Silicon)' : ''}
                  </dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-text-muted">Memory</dt>
                  <dd className="text-right tabular-nums text-text-primary">
                    {report.hardware.totalRamGb.toFixed(1)} GB RAM
                    {report.hardware.gpuVramGb !== null
                      ? ` · ${report.hardware.gpuVramGb.toFixed(1)} GB ${report.hardware.unifiedMemory ? 'unified' : 'VRAM'}`
                      : ''}
                  </dd>
                </div>
                {report.hardware.gpuName ? (
                  <div className="flex justify-between gap-2">
                    <dt className="text-text-muted">Accelerator</dt>
                    <dd className="truncate text-right text-text-primary">
                      {report.hardware.gpuName}
                    </dd>
                  </div>
                ) : null}
              </dl>
              <div className="mt-3 rounded-lg border border-border-subtle bg-surface-sunken/60 px-3 py-2">
                <div className="text-[11px] font-medium text-text-muted">
                  Recommended quantization tier
                </div>
                <div className="mt-0.5 text-xs font-semibold text-text-primary">
                  {report.hardware.recommendedQuantizationTier}
                </div>
                <p className="mt-1 text-xs leading-relaxed text-text-secondary">
                  {report.hardware.recommendedQuantizationDetail}
                </p>
              </div>
            </div>

            {/* 2. llama-server Sidecar */}
            <div className="rounded-xl border border-border-subtle bg-surface p-4">
              <div className="flex items-start justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Wrench className="h-4 w-4 text-text-muted" aria-hidden="true" />
                  <h3 className="text-sm font-medium text-text-primary">
                    {report.sidecar.binaryName} Sidecar
                  </h3>
                </div>
                <StatusPill status={report.sidecar.status} />
              </div>
              <p className="mt-2 text-xs leading-relaxed text-text-secondary">
                {report.sidecar.summary}
              </p>
              <dl className="mt-3 space-y-1 text-xs text-text-secondary">
                <div className="flex justify-between gap-2">
                  <dt className="text-text-muted">Binary</dt>
                  <dd className="text-right text-text-primary">
                    {report.sidecar.exists
                      ? report.sidecar.executable
                        ? 'Present · Executable'
                        : 'Present · Not executable'
                      : 'Missing'}
                  </dd>
                </div>
                {report.sidecar.version ? (
                  <div className="flex justify-between gap-2">
                    <dt className="text-text-muted">Version</dt>
                    <dd className="truncate font-mono text-[11px] text-text-primary">
                      {report.sidecar.version}
                    </dd>
                  </div>
                ) : null}
                <div>
                  <dt className="text-text-muted">Resolved path</dt>
                  <dd className="mt-0.5 break-all font-mono text-[11px] text-text-secondary">
                    {report.sidecar.resolvedPath}
                  </dd>
                </div>
              </dl>
              <ActionableFix fix={report.sidecar.actionableFix} />
            </div>

            {/* 3. Chat Model & Server */}
            <div className="rounded-xl border border-border-subtle bg-surface p-4">
              <div className="flex items-start justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Server className="h-4 w-4 text-text-muted" aria-hidden="true" />
                  <h3 className="text-sm font-medium text-text-primary">Chat Model & Server</h3>
                </div>
                <StatusPill status={report.chatModel.status} />
              </div>
              <p className="mt-2 text-xs leading-relaxed text-text-secondary">
                {report.chatModel.summary}
              </p>
              <dl className="mt-3 space-y-1 text-xs text-text-secondary">
                <div className="flex justify-between gap-2">
                  <dt className="text-text-muted">Provider</dt>
                  <dd className="text-right font-medium text-text-primary">
                    {report.chatModel.provider}
                  </dd>
                </div>
                {report.chatModel.modelName ? (
                  <div className="flex justify-between gap-2">
                    <dt className="text-text-muted">Active model</dt>
                    <dd className="truncate text-right text-text-primary">
                      {report.chatModel.modelName}
                    </dd>
                  </div>
                ) : null}
                {report.chatModel.endpoint ? (
                  <div className="flex justify-between gap-2">
                    <dt className="text-text-muted">Endpoint</dt>
                    <dd className="truncate font-mono text-[11px] text-text-primary">
                      {report.chatModel.endpoint}
                    </dd>
                  </div>
                ) : null}
                <div className="flex justify-between gap-2">
                  <dt className="text-text-muted">Runtime state</dt>
                  <dd className="text-right text-text-primary">
                    {report.chatModel.loaded
                      ? 'Loaded in memory'
                      : report.chatModel.reachable
                        ? 'Reachable · Lazy load'
                        : 'Unavailable'}
                  </dd>
                </div>
              </dl>
              {report.chatModel.availableModels.length > 0 ? (
                <div className="mt-3">
                  <div className="text-[11px] text-text-muted">
                    Available on server ({report.chatModel.availableModels.length})
                  </div>
                  <div className="mt-1 flex flex-wrap gap-1">
                    {report.chatModel.availableModels.slice(0, 6).map((model) => (
                      <span
                        key={model}
                        className="rounded border border-border-subtle bg-surface-raised px-1.5 py-0.5 font-mono text-[11px] text-text-secondary"
                      >
                        {model}
                      </span>
                    ))}
                    {report.chatModel.availableModels.length > 6 ? (
                      <span className="px-1 py-0.5 text-[11px] text-text-muted">
                        +{report.chatModel.availableModels.length - 6} more
                      </span>
                    ) : null}
                  </div>
                </div>
              ) : null}
              <ActionableFix fix={report.chatModel.actionableFix} />
            </div>

            {/* 4. Embedding & Vector Index */}
            <div className="rounded-xl border border-border-subtle bg-surface p-4">
              <div className="flex items-start justify-between gap-2">
                <div className="flex items-center gap-2">
                  <Database className="h-4 w-4 text-text-muted" aria-hidden="true" />
                  <h3 className="text-sm font-medium text-text-primary">
                    Embeddings & Vector Index
                  </h3>
                </div>
                <StatusPill
                  status={
                    report.embeddingModel.status === 'error' ||
                    report.vectorIndex.status === 'error'
                      ? 'error'
                      : report.embeddingModel.status === 'unconfigured'
                        ? 'unconfigured'
                        : report.embeddingModel.status === 'warning' ||
                            report.vectorIndex.status === 'warning'
                          ? 'warning'
                          : 'ok'
                  }
                />
              </div>
              <p className="mt-2 text-xs leading-relaxed text-text-secondary">
                {report.embeddingModel.summary}
              </p>
              <dl className="mt-3 space-y-1 text-xs text-text-secondary">
                {report.embeddingModel.modelName ? (
                  <div className="flex justify-between gap-2">
                    <dt className="text-text-muted">Embedding model</dt>
                    <dd className="truncate text-right text-text-primary">
                      {report.embeddingModel.modelName}
                    </dd>
                  </div>
                ) : null}
                <div className="flex justify-between gap-2">
                  <dt className="text-text-muted">Dimensions</dt>
                  <dd className="text-right tabular-nums text-text-primary">
                    {report.vectorIndex.boundIdentity
                      ? `${report.vectorIndex.indexDimension}d index`
                      : 'Unbound'}
                    {report.embeddingModel.modelDimension !== null
                      ? ` / ${report.embeddingModel.modelDimension}d model`
                      : ''}
                    {' · '}
                    <span
                      className={
                        report.vectorIndex.dimensionCompatible
                          ? 'text-accent'
                          : 'font-medium text-danger-fg'
                      }
                    >
                      {report.vectorIndex.dimensionCompatible ? 'Compatible' : 'Mismatch'}
                    </span>
                  </dd>
                </div>
                <div className="flex justify-between gap-2">
                  <dt className="text-text-muted">Index coverage</dt>
                  <dd className="text-right tabular-nums text-text-primary">
                    {report.vectorIndex.indexedVectors} / {report.vectorIndex.totalChunks} chunks ·{' '}
                    {report.vectorIndex.compression}
                  </dd>
                </div>
              </dl>
              <p className="mt-2 text-xs text-text-muted">{report.vectorIndex.summary}</p>
              <ActionableFix
                fix={report.embeddingModel.actionableFix ?? report.vectorIndex.actionableFix}
              />
            </div>

            {report.loadedRuntimeModels.length > 0 ? (
              <div className="rounded-xl border border-border-subtle bg-surface p-4 sm:col-span-2">
                <div className="flex items-center gap-2">
                  <Sparkles className="h-4 w-4 text-text-muted" aria-hidden="true" />
                  <h3 className="text-sm font-medium text-text-primary">
                    Loaded Runtime Instances ({report.loadedRuntimeModels.length})
                  </h3>
                </div>
                <div className="mt-2 divide-y divide-border-subtle">
                  {report.loadedRuntimeModels.map((inst) => (
                    <div
                      key={`${inst.provider}:${inst.name}`}
                      className="flex flex-wrap items-center justify-between gap-2 py-2 text-xs"
                    >
                      <span className="font-medium text-text-primary">{inst.name}</span>
                      <span className="tabular-nums text-text-muted">
                        {inst.provider} · {inst.contextTokens.toLocaleString()} ctx
                        {inst.inFlight > 0 ? ` · ${inst.inFlight} active` : ' · idle'}
                        {inst.degraded ? ` · degraded: ${inst.degraded}` : ''}
                      </span>
                    </div>
                  ))}
                </div>
              </div>
            ) : null}

            {reconnectError ? (
              <div className="rounded-xl border border-danger-fg/20 bg-danger-muted/40 p-3 text-xs text-danger-fg sm:col-span-2">
                Last recovery attempt failed: {reconnectError}
              </div>
            ) : null}
          </div>
        )}
      </SettingsSection>
    </div>
  );
}
