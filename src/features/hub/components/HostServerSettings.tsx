import { useState } from 'react';

import { ChevronRight, Copy, Server } from 'lucide-react';

import { Button, Input, SettingsRow, SettingsSection, Switch } from '@/components/ui';
import { useHubControlMutations } from '@/features/hub/api/queries';
import type { HubHostStatusDto } from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

const splitList = (raw: string) =>
  raw
    .split(',')
    .map((entry) => entry.trim())
    .filter(Boolean);

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

interface NetworkDraft {
  bindAddr?: string;
  allowHosts?: string;
  allowOrigins?: string;
}

/** The Memory Hub server that runs inside this app, and who may reach it. */
export function HostServerSettings({ host }: { host: HubHostStatusDto }) {
  const { saveHostConfig, startHost, stopHost } = useHubControlMutations();
  // Only what has been typed and not saved, so a status refresh cannot undo it.
  const [draft, setDraft] = useState<NetworkDraft>({});
  const bindAddr = draft.bindAddr ?? host.configuredBindAddr;
  const allowHosts = draft.allowHosts ?? host.allowHosts.join(', ');
  const allowOrigins = draft.allowOrigins ?? host.allowOrigins.join(', ');

  const isRunning = host.state === 'running';
  const mcpUrl = `http://${host.boundAddr ?? host.configuredBindAddr}/mcp`;
  const autoStart = saveHostConfig.isPending
    ? (saveHostConfig.variables?.autoStart ?? host.autoStart)
    : host.autoStart;

  const saved = {
    enabled: host.enabled,
    autoStart: host.autoStart,
    bindAddr: host.configuredBindAddr,
    allowHosts: host.allowHosts,
    allowOrigins: host.allowOrigins,
    defaultVaultSensitivity: host.defaultVaultSensitivity,
  };

  const handleToggle = async (nextRunning: boolean) => {
    try {
      if (nextRunning) {
        const res = await startHost.mutateAsync();
        toast.success(`Memory Hub is running on ${res.boundAddr ?? res.configuredBindAddr}`);
      } else {
        await stopHost.mutateAsync();
        toast.success('Memory Hub stopped');
      }
    } catch (error) {
      toast.error(nextRunning ? 'Could not start Memory Hub' : 'Could not stop Memory Hub', {
        message: errorMessage(error),
      });
    }
  };

  const handleAutoStart = async (checked: boolean) => {
    try {
      await saveHostConfig.mutateAsync({ ...saved, autoStart: checked });
    } catch (error) {
      toast.error('Could not save auto-start setting', { message: errorMessage(error) });
    }
  };

  const handleSaveNetwork = async () => {
    try {
      await saveHostConfig.mutateAsync({
        ...saved,
        bindAddr: bindAddr.trim(),
        allowHosts: splitList(allowHosts),
        allowOrigins: splitList(allowOrigins),
      });
      setDraft({});
      toast.success('Host settings saved');
    } catch (error) {
      toast.error('Could not save host settings', { message: errorMessage(error) });
    }
  };

  return (
    <SettingsSection
      title="In-app Memory Hub server"
      description="Lets AI apps you authorize search your library and memories while Lattice is open. Off by default."
    >
      <SettingsRow
        label="Run Memory Hub in this app"
        hint={
          isRunning
            ? `Running on ${host.boundAddr ?? host.configuredBindAddr}. Only clients with a token can connect.`
            : `Stopped. Turn on to listen on ${host.configuredBindAddr}.`
        }
      >
        <Switch
          checked={isRunning}
          disabled={startHost.isPending || stopHost.isPending}
          onCheckedChange={(checked) => void handleToggle(checked)}
          aria-label="Run Memory Hub in this app"
        />
      </SettingsRow>

      {host.error && (
        <p role="alert" className="text-xs text-danger-fg">
          {host.error}
        </p>
      )}

      <SettingsRow
        label="Start automatically with Lattice"
        hint="Starts the Memory Hub each time you open Lattice."
      >
        <Switch
          checked={autoStart}
          disabled={saveHostConfig.isPending}
          onCheckedChange={(checked) => void handleAutoStart(checked)}
          aria-label="Start automatically with Lattice"
        />
      </SettingsRow>

      <div className="space-y-3 py-4">
        {isRunning && (
          <div className="flex items-center justify-between gap-2 rounded-lg border border-border-subtle bg-surface-sunken/50 px-3 py-2 text-xs">
            <div className="flex min-w-0 items-center gap-2">
              <Server className="h-3.5 w-3.5 shrink-0 text-[hsl(var(--success-fg))]" />
              <code className="truncate font-mono text-text-primary">{mcpUrl}</code>
            </div>
            <Button
              size="sm"
              variant="ghost"
              className="h-7 px-2 text-xs"
              onClick={() => {
                navigator.clipboard.writeText(mcpUrl).then(
                  () => toast.success('Copied MCP endpoint'),
                  (error: unknown) =>
                    toast.error('Could not copy the endpoint', { message: errorMessage(error) }),
                );
              }}
            >
              <Copy className="mr-1 h-3 w-3" />
              Copy
            </Button>
          </div>
        )}

        <details className="group rounded-xl border border-border-subtle bg-surface-sunken/40 p-3">
          <summary className="flex cursor-pointer list-none items-center gap-1.5 text-xs font-medium text-text-secondary [&::-webkit-details-marker]:hidden">
            <ChevronRight className="h-3.5 w-3.5 transition-transform group-open:rotate-90" />
            Network address &amp; reverse-tunnel allowlists
          </summary>
          <div className="mt-3 space-y-3 border-t border-border-subtle pt-3">
            <div>
              <label htmlFor="hub-bind-addr" className="mb-1 block text-xs font-medium text-text-secondary">
                Bind address
              </label>
              <Input
                id="hub-bind-addr"
                value={bindAddr}
                onChange={(e) => setDraft((prev) => ({ ...prev, bindAddr: e.target.value }))}
                placeholder="127.0.0.1:7420"
                className="h-8 font-mono text-xs"
              />
              <p className="mt-1 text-xxs text-text-muted">
                127.0.0.1 accepts connections from this computer only. Any other address lets your
                network reach the Hub over unencrypted HTTP, so prefer a tunnel that adds HTTPS.
              </p>
            </div>
            <div>
              <label htmlFor="hub-allow-hosts" className="mb-1 block text-xs font-medium text-text-secondary">
                Allowed Host headers (comma-separated, for reverse tunnels)
              </label>
              <Input
                id="hub-allow-hosts"
                value={allowHosts}
                onChange={(e) => setDraft((prev) => ({ ...prev, allowHosts: e.target.value }))}
                placeholder="hub.yourdomain.com"
                className="h-8 font-mono text-xs"
              />
            </div>
            <div>
              <label htmlFor="hub-allow-origins" className="mb-1 block text-xs font-medium text-text-secondary">
                Allowed Origin headers (comma-separated)
              </label>
              <Input
                id="hub-allow-origins"
                value={allowOrigins}
                onChange={(e) => setDraft((prev) => ({ ...prev, allowOrigins: e.target.value }))}
                placeholder="https://claude.ai"
                className="h-8 font-mono text-xs"
              />
            </div>
            <div className="flex justify-end">
              <Button
                size="sm"
                disabled={saveHostConfig.isPending}
                onClick={() => void handleSaveNetwork()}
              >
                Save host settings
              </Button>
            </div>
          </div>
        </details>

        <p className="text-xs leading-relaxed text-text-muted">
          Want a Hub that is always on? Run{' '}
          <code className="rounded bg-surface-sunken px-1 py-0.5 font-mono text-xxs">
            lattice-hub serve --bind 127.0.0.1:7420
          </code>{' '}
          on another machine. The app and that command cannot open the same library at once.
        </p>
      </div>
    </SettingsSection>
  );
}
