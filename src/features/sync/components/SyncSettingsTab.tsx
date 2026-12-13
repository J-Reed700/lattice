/**
 * Settings -> Storage & Sync -> Sync
 *
 * Configures end-to-end encrypted multi-device sync against a `lattice-sync`
 * server, shows device registration and checkpoint status, triggers manual
 * sync cycles, and resolves version conflicts.
 */

import { useEffect, useState, type FormEvent } from 'react';

import {
  CheckCircle2,
  Cloud,
  Laptop,
  RefreshCw,
  ShieldCheck,
  Unlink,
} from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog/ConfirmDialog';
import {
  Badge,
  Button,
  Input,
  PageHeader,
  SettingsRow,
  SettingsSection,
} from '@/components/ui';
import { toast } from '@/stores/toastStore';

import { SyncConflictList } from './SyncConflictList';
import {
  useConfigureSyncMutation,
  useDisconnectSyncMutation,
  useRegisterSyncDeviceMutation,
  useResolveSyncConflictMutation,
  useSyncConflictsQuery,
  useSyncNowMutation,
  useSyncStatusQuery,
} from '../hooks/useSyncQuery';

import type { SyncConflictResolutionDto } from '../api/client';

const MIN_TOKEN_LENGTH = 32;
const MIN_PASSPHRASE_LENGTH = 8;

function formatTimestamp(iso: string | null | undefined): string {
  if (!iso) return 'Never';
  const parsed = new Date(iso);
  if (Number.isNaN(parsed.getTime())) return iso;
  return parsed.toLocaleString();
}

export function SyncSettingsTab() {
  const [checkRemote, setCheckRemote] = useState(false);
  const {
    data: status,
    isLoading: isStatusLoading,
    refetch: refetchStatus,
  } = useSyncStatusQuery(checkRemote);
  const { data: conflicts = [] } = useSyncConflictsQuery(false, Boolean(status?.configured));

  const configureMutation = useConfigureSyncMutation();
  const registerMutation = useRegisterSyncDeviceMutation();
  const syncNowMutation = useSyncNowMutation();
  const resolveMutation = useResolveSyncConflictMutation();
  const disconnectMutation = useDisconnectSyncMutation();

  const [serverUrl, setServerUrl] = useState('');
  const [deviceName, setDeviceName] = useState('');
  const [bearerToken, setBearerToken] = useState('');
  const [passphrase, setPassphrase] = useState('');
  const [formError, setFormError] = useState<string | null>(null);
  const [confirmDisconnect, setConfirmDisconnect] = useState(false);
  const [resolvingConflictId, setResolvingConflictId] = useState<number | null>(null);

  useEffect(() => {
    if (status?.serverUrl && !serverUrl) {
      setServerUrl(status.serverUrl);
    }
    if (status?.deviceName && !deviceName) {
      setDeviceName(status.deviceName);
    }
  }, [status?.serverUrl, status?.deviceName, serverUrl, deviceName]);

  const isConfigured = status?.configured === true;
  const isRegistered = status?.registered === true;
  const isBusy =
    configureMutation.isPending ||
    registerMutation.isPending ||
    syncNowMutation.isPending ||
    disconnectMutation.isPending;

  const handleSaveConfiguration = (event: FormEvent) => {
    event.preventDefault();
    setFormError(null);

    const trimmedUrl = serverUrl.trim();
    const trimmedName = deviceName.trim();
    const trimmedToken = bearerToken.trim();

    if (!trimmedUrl) {
      setFormError('Sync server URL is required.');
      return;
    }
    if (!trimmedName) {
      setFormError('Device name is required.');
      return;
    }
    if (!status?.hasBearerToken && !trimmedToken) {
      setFormError('Bearer token is required for initial setup.');
      return;
    }
    if (trimmedToken && trimmedToken.length < MIN_TOKEN_LENGTH) {
      setFormError(`Bearer token must be at least ${MIN_TOKEN_LENGTH} characters.`);
      return;
    }
    if (!status?.hasPassphrase && !passphrase) {
      setFormError('E2EE passphrase is required for initial setup.');
      return;
    }
    if (passphrase && passphrase.length < MIN_PASSPHRASE_LENGTH) {
      setFormError(`E2EE passphrase must be at least ${MIN_PASSPHRASE_LENGTH} characters.`);
      return;
    }

    configureMutation.mutate(
      {
        serverUrl: trimmedUrl,
        deviceName: trimmedName,
        bearerToken: trimmedToken || null,
        passphrase: passphrase || null,
      },
      {
        onSuccess: () => {
          setBearerToken('');
          setPassphrase('');
          toast.success('Sync settings saved', {
            message: 'Credentials stored securely in your OS keychain.',
          });
        },
        onError: (error) => {
          setFormError(error.message);
          toast.error("Couldn't save sync configuration", { message: error.message });
        },
      },
    );
  };

  const handleRegisterDevice = () => {
    registerMutation.mutate(undefined, {
      onSuccess: (next) => {
        toast.success('Device registered', {
          message: next.deviceName
            ? `${next.deviceName} is now linked to the sync server.`
            : 'Device linked to the sync server.',
        });
      },
      onError: (error) => {
        toast.error("Couldn't register device", { message: error.message });
      },
    });
  };

  const handleSyncNow = () => {
    syncNowMutation.mutate(undefined, {
      onSuccess: (summary) => {
        const conflictNote =
          summary.conflictsDetected > 0
            ? `, ${summary.conflictsDetected} conflict${summary.conflictsDetected === 1 ? '' : 's'} detected`
            : '';
        toast.success('Sync complete', {
          message: `Pushed ${summary.pushedCount}, pulled ${summary.pulledCount}${conflictNote}.`,
        });
      },
      onError: (error) => {
        toast.error('Sync failed', { message: error.message });
      },
    });
  };

  const handleCheckRemote = () => {
    if (!checkRemote) {
      setCheckRemote(true);
    } else {
      void refetchStatus();
    }
  };

  const handleResolveConflict = ({
    conflictId,
    resolution,
    mergedTitle,
    mergedContent,
  }: {
    conflictId: number;
    resolution: SyncConflictResolutionDto;
    mergedTitle?: string | null;
    mergedContent?: string | null;
  }) => {
    setResolvingConflictId(conflictId);
    resolveMutation.mutate(
      {
        conflictId,
        resolution,
        mergedTitle: mergedTitle ?? null,
        mergedContent: mergedContent ?? null,
      },
      {
        onSuccess: () => {
          toast.success('Conflict resolved');
        },
        onError: (error) => {
          toast.error("Couldn't resolve conflict", { message: error.message });
        },
        onSettled: () => {
          setResolvingConflictId(null);
        },
      },
    );
  };

  const handleConfirmDisconnect = async () => {
    try {
      await disconnectMutation.mutateAsync();
      setServerUrl('');
      setDeviceName('');
      setBearerToken('');
      setPassphrase('');
      setCheckRemote(false);
      setConfirmDisconnect(false);
      toast.success('Disconnected from sync server');
    } catch (error) {
      setConfirmDisconnect(false);
      toast.error("Couldn't disconnect sync", {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  const statusBadge = !isConfigured ? (
    <Badge variant="outline">Not Configured</Badge>
  ) : isRegistered ? (
    <Badge variant="default">
      <CheckCircle2 aria-hidden="true" className="mr-1 h-3 w-3" />
      Registered
    </Badge>
  ) : (
    <Badge variant="secondary">Configured · Unregistered</Badge>
  );

  return (
    <>
      <PageHeader
        title="Multi-Device Sync"
        description="End-to-end encrypted synchronization across your Lattice devices."
      />

      <div className="mb-4 flex items-start gap-2.5 rounded-lg bg-surface-sunken px-3 py-2.5 text-xs leading-relaxed text-text-secondary">
        <ShieldCheck aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-text-muted" />
        <p>
          Every note title and body is encrypted on-device with ChaCha20-Poly1305 using a key
          derived via Argon2id + HKDF-SHA256 from your passphrase before leaving Lattice. Your
          bearer token and passphrase are kept only in your OS keychain — never in SQLite or logs.
        </p>
      </div>

      <SettingsSection title="Status & Actions">
        <SettingsRow
          label="Connection"
          hint={
            status?.deviceId
              ? `Device ID: ${status.deviceId}`
              : 'Configure a lattice-sync server below to link this device.'
          }
        >
          <div className="flex flex-wrap items-center gap-2">
            {statusBadge}
            {status?.remoteReachable === true && (
              <Badge variant="outline">Server reachable</Badge>
            )}
            {status?.remoteReachable === false && (
              <Badge variant="destructive">Server unreachable</Badge>
            )}
          </div>
        </SettingsRow>

        <SettingsRow
          label="Sync activity"
          hint={
            isStatusLoading
              ? 'Loading sync status…'
              : `Last synced: ${formatTimestamp(status?.lastSyncedAt)} · Sequence ${status?.lastAckedSeq ?? 0}/${status?.serverHighWatermarkSeq ?? 0}`
          }
          stacked
        >
          <div className="flex flex-wrap items-center gap-3 text-xs text-text-secondary">
            <span>
              Pending changes:{' '}
              <strong className="font-medium text-text-primary">
                {status?.pendingOutboxCount ?? 0}
              </strong>
            </span>
            <span>
              Synced documents:{' '}
              <strong className="font-medium text-text-primary">
                {status?.syncedDocumentsCount ?? 0}
              </strong>
            </span>
            <span>
              Conflicts:{' '}
              <strong className="font-medium text-text-primary">
                {status?.pendingConflictsCount ?? 0}
              </strong>
            </span>
          </div>
          {status?.lastError && (
            <p role="alert" className="mt-1.5 text-xs text-danger-fg">
              Last error: {status.lastError}
            </p>
          )}
        </SettingsRow>

        <SettingsRow label="Actions" stacked>
          <div className="flex flex-wrap items-center gap-2">
            <Button
              type="button"
              size="sm"
              disabled={!isConfigured || isBusy}
              onClick={handleSyncNow}
            >
              <RefreshCw
                aria-hidden="true"
                className={`mr-1.5 h-3.5 w-3.5 ${syncNowMutation.isPending ? 'animate-spin' : ''}`}
              />
              {syncNowMutation.isPending ? 'Syncing…' : 'Sync Now'}
            </Button>

            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={!isConfigured || isBusy}
              onClick={handleRegisterDevice}
            >
              <Laptop aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
              {registerMutation.isPending
                ? 'Registering…'
                : isRegistered
                  ? 'Re-register Device'
                  : 'Register Device'}
            </Button>

            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={!isConfigured || isBusy}
              onClick={handleCheckRemote}
            >
              <Cloud aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
              Check Server
            </Button>

            {isConfigured && (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                disabled={isBusy}
                onClick={() => setConfirmDisconnect(true)}
              >
                <Unlink aria-hidden="true" className="mr-1.5 h-3.5 w-3.5" />
                Disconnect
              </Button>
            )}
          </div>
        </SettingsRow>
      </SettingsSection>

      <SettingsSection title="Server & Encryption">
        <form
          id="sync-configuration-form"
          aria-label="Sync configuration"
          onSubmit={handleSaveConfiguration}
          className="flex flex-col gap-3"
        >
          <Input
            label="Sync server URL"
            type="url"
            value={serverUrl}
            disabled={isBusy}
            placeholder="https://sync.example.com"
            autoComplete="off"
            spellCheck={false}
            onChange={(event) => setServerUrl(event.target.value)}
          />

          <Input
            label="Device name"
            type="text"
            value={deviceName}
            disabled={isBusy}
            placeholder="MacBook Pro"
            autoComplete="off"
            onChange={(event) => setDeviceName(event.target.value)}
          />

          <Input
            label="Bearer token"
            type="password"
            value={bearerToken}
            disabled={isBusy}
            autoComplete="off"
            spellCheck={false}
            placeholder={
              status?.hasBearerToken
                ? 'Saved in keychain (leave blank to keep current token)'
                : 'Paste server bearer token (min 32 characters)'
            }
            helperText="Authenticates requests to your lattice-sync server. Stored only in your OS keychain."
            onChange={(event) => setBearerToken(event.target.value)}
          />

          <Input
            label="E2EE passphrase"
            type="password"
            value={passphrase}
            disabled={isBusy}
            autoComplete="new-password"
            spellCheck={false}
            placeholder={
              status?.hasPassphrase
                ? 'Saved in keychain (leave blank to keep current passphrase)'
                : 'Enter a strong passphrase shared across your devices'
            }
            helperText="Use the exact same passphrase on every device so they can decrypt each other's synced notes."
            onChange={(event) => setPassphrase(event.target.value)}
          />

          {formError && (
            <p role="alert" className="text-xs text-danger-fg">
              {formError}
            </p>
          )}

          <div className="flex items-center gap-2 pt-1">
            <Button type="submit" size="sm" disabled={isBusy}>
              {configureMutation.isPending ? 'Saving…' : 'Save Configuration'}
            </Button>
          </div>
        </form>
      </SettingsSection>

      <SettingsSection title={`Conflicts (${conflicts.length})`}>
        <div id="sync-conflicts-panel">
          <SyncConflictList
            conflicts={conflicts}
            resolvingId={resolvingConflictId}
            onResolve={handleResolveConflict}
          />
        </div>
      </SettingsSection>

      <ConfirmDialog
        isOpen={confirmDisconnect}
        title="Disconnect multi-device sync?"
        message="This removes your sync bearer token and E2EE passphrase from the OS keychain and clears local sync checkpoints. Your local notes are not deleted."
        variant="danger"
        confirmLabel="Disconnect"
        onCancel={() => setConfirmDisconnect(false)}
        onConfirm={() => void handleConfirmDisconnect()}
      />
    </>
  );
}
