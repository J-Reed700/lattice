import { useState } from 'react';

import { CheckCircle2, RefreshCw, Unplug, Wifi } from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import {
  Button,
  Input,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingsSection,
} from '@/components/ui';
import { useHubControlMutations } from '@/features/hub/api/queries';
import type { HubPullSyncStatusDto, HubSpokeStatusDto } from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { StopSyncDialog } from './StopSyncDialog';

type Forwarding = 'off' | 'propose_to_hub';

export const asForwarding = (value: string): Forwarding =>
  value === 'propose_to_hub' ? 'propose_to_hub' : 'off';

const errorMessage = (error: unknown) => (error instanceof Error ? error.message : String(error));

function hubOrigin(raw: string | null | undefined): string | null {
  const trimmed = raw?.trim();
  if (!trimmed) return null;
  try {
    return new URL(trimmed).origin;
  } catch {
    return null;
  }
}

/** This installation's connection to another machine's Memory Hub. */
export function SpokeConnectionSettings({ spoke }: { spoke: HubSpokeStatusDto }) {
  const { saveSpokeConfig, testConnection } = useHubControlMutations();
  // Only what has been typed and not saved. The status is read every two seconds
  // during a sync, which must not undo an address being typed.
  const [draft, setDraft] = useState<{ hubUrl?: string; forwarding?: Forwarding }>({});
  const [tokenInput, setTokenInput] = useState('');
  const [stopSyncOpen, setStopSyncOpen] = useState(false);
  const hubUrl = draft.hubUrl ?? spoke.hubUrl ?? '';
  const forwarding = draft.forwarding ?? asForwarding(spoke.memoryForwarding);
  const savedOrigin = hubOrigin(spoke.hubUrl);
  const draftOrigin = hubOrigin(hubUrl);
  const savedMatchesDraft = Boolean(
    spoke.hasCredential && savedOrigin !== null && savedOrigin === draftOrigin,
  );

  const endsRunningSync = spoke.pullSync.state === 'running' && draftOrigin !== savedOrigin;

  const handleSave = async () => {
    setStopSyncOpen(false);
    try {
      await saveSpokeConfig.mutateAsync({
        role: 'spoke',
        hubUrl: hubUrl.trim() || null,
        token: tokenInput.trim() || null,
        memoryForwarding: forwarding,
      });
      setTokenInput('');
      setDraft({});
      toast.success('Hub connection saved');
    } catch (error) {
      toast.error('Could not save the Hub connection', { message: errorMessage(error) });
    }
  };

  const handleTest = async () => {
    try {
      const res = await testConnection.mutateAsync({
        hubUrl: hubUrl.trim() || null,
        token: tokenInput.trim() || null,
      });
      if (res.authenticated) {
        toast.success('Connected to Memory Hub', {
          message: `The Hub offers: ${res.tools.join(', ') || 'no tools'}. What this device may use depends on the access the Hub gave its token.`,
        });
      } else {
        toast.error('Hub connection check failed', { message: res.message });
      }
    } catch (error) {
      toast.error('Hub connection check failed', { message: errorMessage(error) });
    }
  };

  return (
    <>
      <SettingsSection
        title="Remote Hub connection"
        description="The token is kept in a file only your user account can read, outside the library database."
      >
        <div className="space-y-3 py-4">
          <div>
            <label htmlFor="spoke-hub-url" className="mb-1 block text-xs font-medium text-text-secondary">
              Hub URL
            </label>
            <Input
              id="spoke-hub-url"
              value={hubUrl}
              onChange={(e) => {
                setDraft((prev) => ({ ...prev, hubUrl: e.target.value }));
                // Never carry a typed bearer token across a Hub address change.
                setTokenInput('');
              }}
              placeholder="https://hub.example.com"
              className="h-8 font-mono text-xs"
            />
          </div>
          <div>
            <div className="mb-1 flex items-center justify-between">
              <label htmlFor="spoke-hub-token" className="text-xs font-medium text-text-secondary">
                Spoke bearer token
              </label>
              {savedMatchesDraft && (
                <span className="inline-flex items-center gap-1 text-xxs text-[hsl(var(--success-fg))]">
                  <CheckCircle2 className="h-3 w-3" />
                  Token saved
                </span>
              )}
            </div>
            <Input
              id="spoke-hub-token"
              type="password"
              autoComplete="off"
              value={tokenInput}
              onChange={(e) => setTokenInput(e.target.value)}
              placeholder={
                savedMatchesDraft
                  ? '•••••••• (leave blank to keep current)'
                  : spoke.hasCredential && hubUrl.trim()
                    ? 'Paste token for this Hub'
                    : 'Paste spoke token'
              }
              className="h-8 font-mono text-xs"
            />
          </div>

          <div>
            <span className="mb-1 block text-xs font-medium text-text-secondary">
              Memory forwarding
            </span>
            <Select
              value={forwarding}
              onValueChange={(v) => setDraft((prev) => ({ ...prev, forwarding: asForwarding(v) }))}
            >
              <SelectTrigger aria-label="Memory forwarding">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                <SelectItem value="off">Off — keep memories on this device</SelectItem>
                <SelectItem value="propose_to_hub">Propose to Hub — forward new memories for review</SelectItem>
              </SelectContent>
            </Select>
          </div>

          <div className="flex flex-wrap items-center gap-2 pt-1">
            <Button
              size="sm"
              disabled={saveSpokeConfig.isPending}
              onClick={() => (endsRunningSync ? setStopSyncOpen(true) : void handleSave())}
            >
              Save connection
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={testConnection.isPending || !hubUrl.trim()}
              onClick={() => void handleTest()}
            >
              <Wifi className="mr-1.5 h-3.5 w-3.5" />
              {testConnection.isPending ? 'Testing…' : 'Test connection'}
            </Button>
          </div>
        </div>
      </SettingsSection>

      <PullSyncSettings sync={spoke.pullSync} />

      <StopSyncDialog
        isOpen={stopSyncOpen}
        confirmLabel="Stop and save"
        onCancel={() => setStopSyncOpen(false)}
        onConfirm={() => void handleSave()}
      />
    </>
  );
}

const SYNC_STATE_LABELS: Record<string, string> = {
  idle: 'Not syncing',
  running: 'Syncing…',
  failed: 'Stopped by an error',
  completed: 'Up to date',
};

function PullSyncSettings({ sync }: { sync: HubPullSyncStatusDto }) {
  const { startPullSync } = useHubControlMutations();
  const [disconnectOpen, setDisconnectOpen] = useState(false);
  const isBusy = startPullSync.isPending || sync.state === 'running';

  const handleSync = async (disconnect: boolean) => {
    setDisconnectOpen(false);
    try {
      await startPullSync.mutateAsync(disconnect);
      toast.success(
        disconnect ? 'Copying everything before disconnecting' : 'Started syncing from the Hub',
      );
    } catch (error) {
      toast.error('Could not start the sync', { message: errorMessage(error) });
    }
  };

  return (
    <SettingsSection
      title="Sync from the Hub"
      description="Copies documents and memories from your Hub to this device. An interrupted sync continues where it stopped, and Restricted spaces here stay Restricted."
    >
      <div className="py-4 text-xs">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span role="status" className="font-medium text-text-primary">
            {SYNC_STATE_LABELS[sync.state] ?? sync.state}
          </span>
          <span className="text-text-muted tabular-nums">
            Documents: {sync.docsSynced} copied, {sync.docsDeduped} already here · Memories:{' '}
            {sync.memoriesSynced} copied
          </span>
        </div>
        {sync.completedAt && (
          <p className="mt-1 text-text-muted">
            Last finished {new Date(sync.completedAt).toLocaleString()}
          </p>
        )}
        {sync.lastError && (
          <p role="alert" className="mt-2 text-danger-fg">
            {sync.lastError}
          </p>
        )}
        <div className="mt-3 flex flex-wrap gap-2">
          <Button size="sm" variant="outline" disabled={isBusy} onClick={() => void handleSync(false)}>
            <RefreshCw className="mr-1.5 h-3.5 w-3.5" />
            Sync now
          </Button>
          <Button
            size="sm"
            variant="ghost"
            className="text-danger-fg"
            disabled={isBusy}
            onClick={() => setDisconnectOpen(true)}
          >
            <Unplug className="mr-1.5 h-3.5 w-3.5" />
            Copy all &amp; disconnect
          </Button>
        </div>
      </div>

      <ConfirmDialog
        isOpen={disconnectOpen}
        onCancel={() => setDisconnectOpen(false)}
        onConfirm={() => void handleSync(true)}
        variant="warning"
        title="Copy everything and disconnect?"
        message="Lattice copies every remaining document and memory from your Hub, then stops using it. If the copy fails, you stay connected."
        confirmLabel="Copy and disconnect"
      />
    </SettingsSection>
  );
}
