import { useMemo, useState } from 'react';

import {
  Check,
  ChevronRight,
  KeyRound,
  Lock,
  Plus,
  RefreshCw,
  Shield,
  SlidersHorizontal,
  UserX,
} from 'lucide-react';

import { ConfirmDialog, useDiscardGuard } from '@/components/ConfirmDialog';
import { EmptyState } from '@/components/EmptyState';
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
  Input,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
  SettingsSection,
  Switch,
} from '@/components/ui';
import {
  useHubAccessPreviewQuery,
  useHubClientsQuery,
  useHubControlMutations,
  useHubVaultsQuery,
} from '@/features/hub/api/queries';
import type { HubClientDto, HubClientTokenResultDto, HubGrantDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';
import {
  formatBlockReason,
  formatShortDate,
  normalizeSensitivity,
  SENSITIVITY_META,
} from '@/shared/memory/formatters';
import { toast } from '@/stores/toastStore';

import { ClientTokenRevealDialog } from './ClientTokenRevealDialog';

const ALL_CAPABILITIES = [
  { id: 'search', label: 'Search', hint: 'Hybrid search over granted vaults' },
  { id: 'read', label: 'Read', hint: 'Read source passages & documents' },
  { id: 'recall', label: 'Recall', hint: 'Read saved memory facts' },
  { id: 'propose', label: 'Propose', hint: 'Submit new memory proposals' },
  { id: 'revise', label: 'Revise', hint: 'Propose corrections/forgets/checks' },
  { id: 'import', label: 'Import', hint: 'Upload & adopt documents (spokes)' },
  { id: 'sync', label: 'Sync', hint: 'Copy documents & memories to another Lattice' },
] as const;

const capabilityLabel = (id: string) => ALL_CAPABILITIES.find((cap) => cap.id === id)?.label ?? id;

const PRESET_GRANTS: Record<'owner' | 'builder' | 'spoke' | 'spokeSync', HubGrantDto> = {
  owner: {
    readVaultsMode: 'all',
    readVaultIds: [],
    readCeiling: 'sensitive',
    includePersonalMemory: true,
    writeVaultsMode: 'all',
    writeVaultIds: [],
    capabilities: ['search', 'read', 'recall', 'propose', 'revise'],
    autoAcceptPoolMemory: false,
  },
  builder: {
    readVaultsMode: 'all',
    readVaultIds: [],
    readCeiling: 'personal',
    includePersonalMemory: true,
    writeVaultsMode: 'all',
    writeVaultIds: [],
    capabilities: ['search', 'read', 'recall', 'propose'],
    autoAcceptPoolMemory: false,
  },
  spoke: {
    readVaultsMode: 'only',
    readVaultIds: [],
    readCeiling: null,
    includePersonalMemory: false,
    writeVaultsMode: 'all',
    writeVaultIds: [],
    capabilities: ['import', 'propose'],
    autoAcceptPoolMemory: false,
  },
  // The `spoke-sync` preset of the `lattice-hub` command line.
  spokeSync: {
    readVaultsMode: 'all',
    readVaultIds: [],
    readCeiling: 'sensitive',
    includePersonalMemory: true,
    writeVaultsMode: 'all',
    writeVaultIds: [],
    capabilities: ['import', 'propose', 'sync'],
    autoAcceptPoolMemory: false,
  },
};

/** Whether two grants allow the same. Their lists are sets: a box ticked again moves to the end. */
function sameGrant(a: HubGrantDto, b: HubGrantDto): boolean {
  return (Object.keys(a) as (keyof HubGrantDto)[]).every((key) => {
    const left = a[key];
    const right = b[key];
    return Array.isArray(left) && Array.isArray(right)
      ? left.length === right.length && left.every((id) => right.includes(id))
      : left === right;
  });
}

function AccessRow({
  name,
  canRead,
  canWrite = false,
  blockedBecause,
}: {
  name: string;
  canRead: boolean;
  canWrite?: boolean;
  blockedBecause: string;
}) {
  return (
    <li className="flex items-center justify-between gap-2">
      <span className="truncate font-medium text-text-primary">{name}</span>
      <span className="flex shrink-0 items-center gap-2 text-xxs">
        {canRead ? (
          <span className="inline-flex items-center gap-0.5 text-[hsl(var(--success-fg))]">
            <Check className="h-3 w-3" /> Read
          </span>
        ) : (
          <span className="text-text-muted">No read ({blockedBecause})</span>
        )}
        {canWrite && (
          <span className="inline-flex items-center gap-0.5 text-accent">
            <Check className="h-3 w-3" /> Write
          </span>
        )}
      </span>
    </li>
  );
}

export function ClientsGrantsSection() {
  const clientsQuery = useHubClientsQuery();
  const vaultsQuery = useHubVaultsQuery();
  const { createClient, updateClientGrant, rotateClientToken, revokeClient } =
    useHubControlMutations();

  const [editorOpen, setEditorOpen] = useState(false);
  const [editingClient, setEditingClient] = useState<HubClientDto | null>(null);
  const [name, setName] = useState('');
  const [grant, setGrant] = useState<HubGrantDto>(PRESET_GRANTS.builder);
  // What the editor opened with, to tell whether closing it would lose anything.
  const [opened, setOpened] = useState({ name: '', grant: PRESET_GRANTS.builder });
  const [tokenReveal, setTokenReveal] = useState<HubClientTokenResultDto | null>(null);
  const [revokingClient, setRevokingClient] = useState<HubClientDto | null>(null);
  const [rotatingClient, setRotatingClient] = useState<HubClientDto | null>(null);

  const previewQuery = useHubAccessPreviewQuery(editorOpen ? grant : null);
  const discard = useDiscardGuard({
    open: editorOpen,
    dirty: name !== opened.name || !sameGrant(grant, opened.grant),
    onClose: () => setEditorOpen(false),
  });

  const clients = useMemo(() => clientsQuery.data ?? [], [clientsQuery.data]);
  const activeClients = useMemo(() => clients.filter((c) => !c.revokedAt), [clients]);
  const revokedClients = useMemo(() => clients.filter((c) => Boolean(c.revokedAt)), [clients]);
  const vaults = vaultsQuery.data?.vaults ?? [];
  const archivedIds = new Set(vaults.filter((v) => v.isArchived).map((v) => v.spaceId));
  const vaultName = (id: string, name: string) =>
    archivedIds.has(id) ? `${name} (archived)` : name;

  const openCreate = () => {
    setEditingClient(null);
    setName('');
    setGrant(PRESET_GRANTS.builder);
    setOpened({ name: '', grant: PRESET_GRANTS.builder });
    setEditorOpen(true);
  };

  const openEdit = (client: HubClientDto) => {
    setEditingClient(client);
    setName(client.name);
    setGrant({ ...client.grant });
    setOpened({ name: client.name, grant: client.grant });
    setEditorOpen(true);
  };

  const toggleCap = (capId: string) => {
    setGrant((prev) => ({
      ...prev,
      capabilities: prev.capabilities.includes(capId)
        ? prev.capabilities.filter((c) => c !== capId)
        : [...prev.capabilities, capId],
    }));
  };

  const toggleVaultSelection = (field: 'readVaultIds' | 'writeVaultIds', spaceId: string) => {
    setGrant((prev) => ({
      ...prev,
      [field]: prev[field].includes(spaceId)
        ? prev[field].filter((id) => id !== spaceId)
        : [...prev[field], spaceId],
    }));
  };

  const handleSave = async (event: React.FormEvent) => {
    event.preventDefault();
    try {
      if (editingClient) {
        await updateClientGrant.mutateAsync({
          clientId: editingClient.id,
          grant,
        });
        setEditorOpen(false);
        toast.success(`Updated permissions for ${editingClient.name}`);
      } else {
        const created = await createClient.mutateAsync({
          name: name.trim(),
          preset: null,
          grant,
        });
        setEditorOpen(false);
        setTokenReveal(created);
      }
    } catch (error) {
      toast.error(editingClient ? 'Could not update grant' : 'Could not create client', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  const handleRotate = async (client: HubClientDto) => {
    try {
      const rotated = await rotateClientToken.mutateAsync(client.id);
      setTokenReveal(rotated);
    } catch (error) {
      toast.error('Could not rotate token', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  const handleRevoke = async () => {
    if (!revokingClient) return;
    const target = revokingClient;
    setRevokingClient(null);
    try {
      await revokeClient.mutateAsync(target.id);
      toast.success(`Revoked ${target.name} — token invalidated immediately`);
    } catch (error) {
      toast.error('Could not revoke client', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  return (
    <div className="space-y-6">
      <SettingsSection
        title="Connected clients & grants"
        description="A change here applies to the app's next request. No app can be given a Restricted space."
        actions={
          <Button size="sm" onClick={openCreate}>
            <Plus className="mr-1.5 h-3.5 w-3.5" />
            Add client
          </Button>
        }
      >
        <div className="py-4">
          {clientsQuery.isPending ? (
            <p className="text-xs text-text-muted">Loading clients…</p>
          ) : clientsQuery.error ? (
            <p role="alert" className="text-xs text-danger-fg">
              Could not load clients: {clientsQuery.error.message}
            </p>
          ) : activeClients.length === 0 ? (
            <EmptyState
              className="py-8"
              title="No active clients"
              description="Create a scoped bearer token for Claude Code, Builder, Cursor, or a Lattice spoke."
            />
          ) : (
            <ul className="space-y-2.5">
              {activeClients.map((client) => (
                <li
                  key={client.id}
                  data-testid="hub-client-row"
                  className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-border-subtle bg-surface p-3.5"
                >
                  <div className="min-w-0 flex-1">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="text-sm font-semibold text-text-primary">{client.name}</span>
                      <span className="rounded bg-accent/12 px-1.5 py-0.5 text-xxs font-medium text-accent">
                        {client.grant.readCeiling
                          ? `Reads ≤ ${SENSITIVITY_META[normalizeSensitivity(client.grant.readCeiling)].label}`
                          : 'Write-only'}
                      </span>
                    </div>
                    <p className="mt-1 text-xs text-text-muted">
                      Capabilities: {client.grant.capabilities.map(capabilityLabel).join(', ') || 'none'} ·
                      Created{' '}
                      {formatShortDate(client.createdAt)}
                      {client.lastSeenAt ? ` · Last seen ${formatShortDate(client.lastSeenAt)}` : ''}
                    </p>
                  </div>

                  <div className="flex items-center gap-1.5">
                    <Button size="sm" variant="outline" onClick={() => openEdit(client)}>
                      <SlidersHorizontal className="mr-1 h-3.5 w-3.5" />
                      Grant
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={rotateClientToken.isPending}
                      onClick={() => setRotatingClient(client)}
                    >
                      <RefreshCw className="mr-1 h-3.5 w-3.5" />
                      Rotate
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      className="text-danger-fg"
                      onClick={() => setRevokingClient(client)}
                    >
                      <UserX className="mr-1 h-3.5 w-3.5" />
                      Revoke
                    </Button>
                  </div>
                </li>
              ))}
            </ul>
          )}

          {revokedClients.length > 0 && (
            <details className="group mt-4 rounded-xl border border-border-subtle bg-surface-sunken/40 p-3">
              <summary className="flex cursor-pointer list-none items-center gap-1.5 text-xs font-medium text-text-muted [&::-webkit-details-marker]:hidden">
                <ChevronRight className="h-3.5 w-3.5 transition-transform group-open:rotate-90" />
                Revoked clients ({revokedClients.length})
              </summary>
              <ul className="mt-2 space-y-1.5 border-t border-border-subtle pt-2 text-xs text-text-muted">
                {revokedClients.map((c) => (
                  <li key={c.id} className="flex items-center justify-between">
                    <span className="line-through">{c.name}</span>
                    <span className="tabular-nums">Revoked {formatShortDate(c.revokedAt)}</span>
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
      </SettingsSection>

      {/* Create / Edit Grant Dialog */}
      <Dialog open={editorOpen} onOpenChange={discard.onOpenChange}>
        <DialogContent
          className="max-h-[85vh] max-w-2xl overflow-y-auto"
          onInteractOutside={discard.onInteractOutside}
        >
          <DialogTitle>
            {editingClient ? `Edit grant for ${editingClient.name}` : 'Add Memory Hub client'}
          </DialogTitle>
          <DialogDescription>
            Changes apply on the very next request. Restricted vaults are excluded automatically.
          </DialogDescription>

          <form onSubmit={(e) => void handleSave(e)} className="mt-3 space-y-4">
            {!editingClient && (
              <>
                <div>
                  <label htmlFor="hub-client-name" className="mb-1 block text-xs font-medium text-text-secondary">
                    Client name
                  </label>
                  <Input
                    id="hub-client-name"
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="e.g., Claude Code (MacBook)"
                    autoFocus
                  />
                </div>

                <div>
                  <span className="mb-1.5 block text-xs font-medium text-text-secondary">
                    Start from preset
                  </span>
                  <div className="grid grid-cols-2 gap-2">
                    {(
                      [
                        { id: 'owner', label: 'Owner (Claude Code)', sub: 'Reads ≤ Sensitive · Propose & Revise' },
                        { id: 'builder', label: 'Builder / IDE', sub: 'Reads ≤ Personal · Propose' },
                        { id: 'spoke', label: 'Lattice Spoke', sub: 'Write-only · Import & Propose' },
                        { id: 'spokeSync', label: 'Spoke with sync', sub: 'Reads ≤ Sensitive · Import, Propose & Sync' },
                      ] as const
                    ).map((p) => (
                      <button
                        key={p.id}
                        type="button"
                        onClick={() => setGrant({ ...PRESET_GRANTS[p.id] })}
                        className="rounded-lg border border-border-subtle bg-surface-sunken/50 p-2.5 text-left hover:border-border-default"
                      >
                        <p className="text-xs font-semibold text-text-primary">{p.label}</p>
                        <p className="mt-0.5 text-xxs text-text-muted">{p.sub}</p>
                      </button>
                    ))}
                  </div>
                </div>
              </>
            )}

            {/* Read Ceiling & Personal Memory */}
            <div className="grid grid-cols-2 gap-3">
              <div>
                <span className="mb-1 block text-xs font-medium text-text-secondary">
                  Maximum read sensitivity
                </span>
                <Select
                  value={grant.readCeiling ?? 'none'}
                  onValueChange={(v) =>
                    setGrant((prev) => ({
                      ...prev,
                      readCeiling: v === 'none' ? null : v,
                      includePersonalMemory: v === 'none' || v === 'public' ? false : prev.includePersonalMemory,
                    }))
                  }
                >
                  <SelectTrigger aria-label="Maximum read sensitivity">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="none">None (write-only)</SelectItem>
                    <SelectItem value="public">Public only</SelectItem>
                    <SelectItem value="personal">Personal &amp; Public</SelectItem>
                    <SelectItem value="sensitive">Sensitive, Personal &amp; Public</SelectItem>
                  </SelectContent>
                </Select>
                <p className="mt-1 flex items-center gap-1 text-xxs text-text-muted">
                  <Lock className="h-3 w-3" />
                  Restricted vaults cannot be granted.
                </p>
              </div>

              <div className="space-y-2.5 pt-5">
                <label className="flex items-center justify-between gap-2 text-xs text-text-secondary">
                  <span>Include global Personal memories</span>
                  <Switch
                    checked={grant.includePersonalMemory}
                    disabled={!grant.readCeiling || grant.readCeiling === 'public'}
                    onCheckedChange={(checked) =>
                      setGrant((prev) => ({ ...prev, includePersonalMemory: checked }))
                    }
                  />
                </label>
                <label className="flex items-center justify-between gap-2 text-xs text-text-secondary">
                  <span>Auto-accept trusted space proposals</span>
                  <Switch
                    checked={grant.autoAcceptPoolMemory}
                    onCheckedChange={(checked) =>
                      setGrant((prev) => ({ ...prev, autoAcceptPoolMemory: checked }))
                    }
                  />
                </label>
              </div>
            </div>

            {/* Capabilities */}
            <div>
              <span className="mb-1.5 block text-xs font-medium text-text-secondary">
                Capabilities
              </span>
              <div className="grid grid-cols-3 gap-2">
                {ALL_CAPABILITIES.map((cap) => {
                  const active = grant.capabilities.includes(cap.id);
                  return (
                    <button
                      key={cap.id}
                      type="button"
                      onClick={() => toggleCap(cap.id)}
                      aria-pressed={active}
                      className={cn(
                        'rounded-lg border px-2.5 py-2 text-left transition-colors',
                        active
                          ? 'border-accent bg-accent/10 text-text-primary'
                          : 'border-border-subtle text-text-muted hover:border-border-default',
                      )}
                    >
                      <p className="text-xs font-medium">{cap.label}</p>
                      <p className="text-xxs leading-tight text-text-muted">{cap.hint}</p>
                    </button>
                  );
                })}
              </div>
            </div>

            {/* Vault Selectors */}
            {vaultsQuery.error && (
              <div role="alert" className="text-xs text-danger-fg">
                Could not load spaces: {vaultsQuery.error.message}
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  className="ml-2"
                  disabled={vaultsQuery.isFetching}
                  onClick={() => void vaultsQuery.refetch()}
                >
                  Retry
                </Button>
              </div>
            )}
            <div className="grid grid-cols-2 gap-3">
              <div className="rounded-lg border border-border-subtle p-2.5">
                <div className="mb-2 flex items-center justify-between">
                  <span id="hub-read-vaults-label" className="text-xs font-medium text-text-secondary">
                    Read vaults
                  </span>
                  <Select
                    value={grant.readVaultsMode}
                    onValueChange={(m) => setGrant((prev) => ({ ...prev, readVaultsMode: m }))}
                  >
                    <SelectTrigger aria-labelledby="hub-read-vaults-label" className="h-7 w-28 text-xs">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="all">All vaults</SelectItem>
                      <SelectItem value="only">Selected only</SelectItem>
                    </SelectContent>
                  </Select>
                </div>
                {grant.readVaultsMode === 'only' && (
                  <div className="max-h-28 space-y-1 overflow-y-auto text-xs">
                    {vaults.map((v) => (
                      <label key={v.spaceId} className="flex items-center gap-2">
                        <input
                          type="checkbox"
                          checked={grant.readVaultIds.includes(v.spaceId)}
                          onChange={() => toggleVaultSelection('readVaultIds', v.spaceId)}
                          className="accent-accent"
                        />
                        <span className="truncate">{vaultName(v.spaceId, v.name)}</span>
                      </label>
                    ))}
                  </div>
                )}
              </div>

              <div className="rounded-lg border border-border-subtle p-2.5">
                <div className="mb-2 flex items-center justify-between">
                  <span id="hub-write-vaults-label" className="text-xs font-medium text-text-secondary">
                    Write vaults
                  </span>
                  <Select
                    value={grant.writeVaultsMode}
                    onValueChange={(m) => setGrant((prev) => ({ ...prev, writeVaultsMode: m }))}
                  >
                    <SelectTrigger aria-labelledby="hub-write-vaults-label" className="h-7 w-28 text-xs">
                      <SelectValue />
                    </SelectTrigger>
                    <SelectContent>
                      <SelectItem value="all">All vaults</SelectItem>
                      <SelectItem value="only">Selected only</SelectItem>
                    </SelectContent>
                  </Select>
                </div>
                {grant.writeVaultsMode === 'only' && (
                  <div className="max-h-28 space-y-1 overflow-y-auto text-xs">
                    {vaults.map((v) => (
                      <label key={v.spaceId} className="flex items-center gap-2">
                        <input
                          type="checkbox"
                          checked={grant.writeVaultIds.includes(v.spaceId)}
                          onChange={() => toggleVaultSelection('writeVaultIds', v.spaceId)}
                          className="accent-accent"
                        />
                        <span className="truncate">{vaultName(v.spaceId, v.name)}</span>
                      </label>
                    ))}
                  </div>
                )}
              </div>
            </div>

            {/* Live Policy Access Matrix (evaluated in Rust!) */}
            <div className="rounded-xl border border-border-subtle bg-surface-sunken/50 p-3">
              <div className="mb-2 flex items-center gap-1.5 text-xs font-semibold text-text-primary">
                <Shield className="h-3.5 w-3.5 text-accent" />
                <span>Live effective access preview</span>
              </div>
              {previewQuery.isPending ? (
                <p className="text-xs text-text-muted">Evaluating policy…</p>
              ) : previewQuery.error ? (
                <p className="text-xs text-danger-fg">{previewQuery.error.message}</p>
              ) : (
                <ul className="space-y-1 text-xs">
                  {previewQuery.data?.vaults.map((v) => (
                    <AccessRow
                      key={v.vaultId}
                      name={vaultName(v.vaultId, v.name)}
                      canRead={v.canRead}
                      canWrite={v.canWrite}
                      blockedBecause={formatBlockReason(v.readBlockReason)}
                    />
                  ))}
                  {previewQuery.data && (
                    <AccessRow
                      name="Unfiled documents"
                      canRead={previewQuery.data.unfiledCanRead}
                      blockedBecause={
                        // Unfiled documents are not a vault, so the vault wording would mislead.
                        previewQuery.data.unfiledBlockReason === 'restricted'
                          ? 'Set to Restricted'
                          : formatBlockReason(previewQuery.data.unfiledBlockReason)
                      }
                    />
                  )}
                </ul>
              )}
            </div>

            <div className="flex justify-end gap-2 pt-1">
              <Button type="button" variant="ghost" size="sm" onClick={() => setEditorOpen(false)}>
                Cancel
              </Button>
              <Button
                type="submit"
                size="sm"
                disabled={
                  (!editingClient && !name.trim()) ||
                  createClient.isPending ||
                  updateClientGrant.isPending
                }
              >
                {editingClient ? (
                  'Save grant'
                ) : (
                  <>
                    <KeyRound className="mr-1.5 h-3.5 w-3.5" />
                    Create &amp; mint token
                  </>
                )}
              </Button>
            </div>
          </form>
        </DialogContent>
      </Dialog>
      {discard.confirmDialog}

      <ClientTokenRevealDialog result={tokenReveal} onClose={() => setTokenReveal(null)} />

      <ConfirmDialog
        isOpen={revokingClient !== null}
        onCancel={() => setRevokingClient(null)}
        onConfirm={() => void handleRevoke()}
        variant="danger"
        title={`Revoke “${revokingClient?.name ?? ''}”?`}
        message="Its bearer token will immediately fail with HTTP 401 on the next request. Existing audit entries and accepted memories remain intact."
        confirmLabel="Revoke client"
      />

      <ConfirmDialog
        isOpen={rotatingClient !== null}
        onCancel={() => setRotatingClient(null)}
        onConfirm={() => {
          if (!rotatingClient) return;
          setRotatingClient(null);
          void handleRotate(rotatingClient);
        }}
        variant="warning"
        title={`Replace the token for “${rotatingClient?.name ?? ''}”?`}
        message="The current token stops working immediately. The client stays disconnected until you give it the new one."
        confirmLabel="Replace token"
      />
    </div>
  );
}
