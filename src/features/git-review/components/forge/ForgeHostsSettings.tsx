import { useMemo, useState } from 'react';

import { ShieldCheck } from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/Checkbox';
import { SettingsSection } from '@/components/ui/SettingsSection';
import type * as Wire from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

import { AddHostForm, TokenForm } from './ForgeHostForms';
import { useForgeHosts, useRemoveForgeHost, useSaveForgeHost, useTestForgeHost } from '../../api/forge';
import { useConnectForgeHost } from '../../hooks/useConnectForgeHost';
import { EVERY_NOUN_PLURAL, forgeLabels, WELL_KNOWN_HOSTS } from '../../model/forgeLabels';
import { whenAgo } from '../../model/format';

/** A host as the list shows it: one Lattice has, or one it offers to connect. */
interface Entry {
  host: string;
  kind: Wire.ForgeKindDto;
  saved: Wire.ForgeHostDto | null;
}

function entriesOf(saved: readonly Wire.ForgeHostDto[]): Entry[] {
  const listed: Entry[] = saved.map((host) => ({ host: host.host, kind: host.kind, saved: host }));
  const offered: Entry[] = WELL_KNOWN_HOSTS.filter((known) => !saved.some((host) => host.host === known.host)).map((known) => ({
    ...known,
    saved: null,
  }));
  return [...listed, ...offered];
}

function HostRow({ entry }: { entry: Entry }) {
  const labels = forgeLabels(entry.kind);
  const { saved } = entry;
  const [editing, setEditing] = useState(false);
  const [removing, setRemoving] = useState(false);
  const connection = useConnectForgeHost();
  const test = useTestForgeHost();
  const remove = useRemoveForgeHost();
  const save = useSaveForgeHost();

  const submitToken = async (token: string) => {
    try {
      const user = await connection.connect({
        host: entry.host,
        kind: entry.kind,
        apiBase: saved?.apiBase ?? null,
        aliases: saved?.aliases ?? [],
        token,
      });
      setEditing(false);
      toast.success(`Connected to ${labels.host}`, { message: `Signed in as @${user.login}.` });
    } catch {
      // The form shows why; the token stays in the box for the person to correct.
    }
  };

  const retest = () =>
    test.mutate(
      { host: entry.host },
      { onError: (error) => toast.error(`${entry.host} didn't accept the token`, { message: error.message }) },
    );

  /** Whether Lattice may publish to the host is the person's to say, whatever the token could do. */
  const setReadOnly = (readOnly: boolean) => {
    if (!saved) return;
    save.mutate(
      { host: saved.host, kind: saved.kind, apiBase: saved.apiBase, aliases: saved.aliases, readOnly },
      { onError: (error) => toast.error(`Couldn't change ${entry.host}`, { message: error.message }) },
    );
  };

  // A built-in host with no token is listed ready to connect with nothing to
  // remove; a custom saved host can always be removed even if its token was
  // cleared or failed to save.
  const connected = saved?.hasToken === true;
  const isWellKnown = WELL_KNOWN_HOSTS.some((known) => known.host === entry.host);
  const removable = connected || (Boolean(saved) && !isWellKnown);
  const status = !connected
    ? 'Not connected'
    : saved.username
      ? `Signed in as @${saved.username}${saved.verifiedAt ? ` · checked ${whenAgo(saved.verifiedAt)}` : ''}`
      : 'Token saved';

  return (
    <li className="flex flex-col gap-2 border-b border-border-subtle py-3">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <labels.Icon aria-hidden="true" className="h-4 w-4 shrink-0 text-text-muted" />
        <div className="min-w-0 flex-1 basis-48">
          <p className="truncate text-sm font-medium text-text-primary">
            {entry.host} <span className="font-normal text-text-muted">{labels.host}</span>
          </p>
          <p className="truncate text-xs text-text-muted">{status}</p>
          {connected && saved.readOnly && (
            <p className="text-xs text-warning-fg">Reading only: Lattice won&apos;t publish to this host, so it offers no comments or reviews here.</p>
          )}
        </div>
        {!editing && (
          <div className="flex flex-wrap items-center gap-1">
            {connected && (
              <Button type="button" size="sm" variant="outline" disabled={test.isPending} onClick={retest}>
                {test.isPending ? 'Testing…' : 'Test'}
              </Button>
            )}
            <Button type="button" size="sm" variant={connected ? 'ghost' : 'outline'} onClick={() => setEditing(true)}>
              {connected ? 'Replace token' : 'Connect'}
            </Button>
            {removable && (
              <Button
                type="button"
                size="sm"
                variant="ghost"
                aria-label={`Remove ${entry.host}`}
                className="text-text-secondary hover:bg-danger-muted hover:text-danger-fg"
                onClick={() => setRemoving(true)}
              >
                Remove
              </Button>
            )}
          </div>
        )}
      </div>
      {connected && !editing && (
        <div className="pl-7">
          <Checkbox
            label="Read only"
            description="Lattice reads this host and never offers to publish to it."
            checked={saved.readOnly}
            disabled={save.isPending}
            onCheckedChange={setReadOnly}
          />
        </div>
      )}
      {editing && (
        <TokenForm
          host={entry.host}
          kind={entry.kind}
          submitLabel="Save and check"
          pending={connection.pending}
          error={connection.rejected ? `Saved, but ${entry.host} didn't accept it: ${connection.rejected}` : connection.failed}
          onSubmit={(token) => void submitToken(token)}
          onCancel={() => {
            connection.reset();
            setEditing(false);
          }}
        />
      )}
      <ConfirmDialog
        isOpen={removing}
        title={`Remove ${entry.host}?`}
        message={`Its token is deleted from your keychain. Reviews linked to ${entry.host} keep what was imported, but can no longer sync or publish.`}
        variant="danger"
        confirmLabel="Remove"
        onCancel={() => setRemoving(false)}
        onConfirm={async () => {
          try {
            await remove.mutateAsync({ host: entry.host });
            setRemoving(false);
          } catch (error) {
            setRemoving(false);
            toast.error(`Couldn't remove ${entry.host}`, { message: error instanceof Error ? error.message : String(error) });
          }
        }}
      />
    </li>
  );
}

/**
 * Settings → Review → Code hosts (design §11.8): the hosts Lattice has been
 * given, each with who its token is for, and the two most common ready to
 * connect. A token is pasted once, tested at once and kept in the keychain.
 */
export function ForgeHostsSettings({ inDialog = false }: { inDialog?: boolean }) {
  const hosts = useForgeHosts();
  const [adding, setAdding] = useState(false);
  const connection = useConnectForgeHost();
  const entries = useMemo(() => entriesOf(hosts.data ?? []), [hosts.data]);

  const add = async (host: Parameters<typeof connection.connect>[0]) => {
    try {
      const user = await connection.connect(host);
      setAdding(false);
      toast.success(`Connected to ${host.host}`, { message: `Signed in as @${user.login}.` });
    } catch {
      // The form shows why.
    }
  };

  const addButton = !adding ? (
    <Button type="button" variant="outline" size="sm" onClick={() => setAdding(true)}>
      Add host…
    </Button>
  ) : null;

  const content = (
    <div className="flex flex-col gap-3">
      <div className="mt-3 flex items-start gap-2.5 rounded-lg border border-border-subtle bg-surface-sunken/70 px-3 py-2.5 text-xs leading-relaxed text-text-secondary">
        <ShieldCheck aria-hidden="true" className="mt-0.5 h-4 w-4 shrink-0 text-text-muted" />
        <p>
          Connect a code host to review its {EVERY_NOUN_PLURAL} here: read the description, the conversation and every code thread,
          and, when you choose, reply and submit a review. A token lets Lattice read them and, only when you publish, write your
          comments. It stays in your keychain: never in the database, a prompt or a log. Nothing is sent to a host until you add it,
          and then only for reviews you link to a change request on it.
        </p>
      </div>
      {hosts.isError && (
        <p role="alert" className="text-xs text-danger-fg">
          The hosts couldn&apos;t be listed: {hosts.error.message}
        </p>
      )}
      {hosts.isPending && <p className="text-xs text-text-muted">Loading…</p>}
      {hosts.data && (
        <ul aria-label="Hosts" className="border-t border-border-subtle">
          {entries.map((entry) => (
            <HostRow key={entry.host} entry={entry} />
          ))}
        </ul>
      )}
      {adding ? (
        <AddHostForm
          pending={connection.pending}
          error={connection.rejected ? `Saved, but the host didn't accept the token: ${connection.rejected}` : connection.failed}
          onSubmit={(host) => void add(host)}
          onCancel={() => {
            connection.reset();
            setAdding(false);
          }}
        />
      ) : (
        inDialog && <div className="self-start">{addButton}</div>
      )}
    </div>
  );

  if (inDialog) {
    return (
      <section aria-label="Code hosts" className="flex flex-col">
        {content}
      </section>
    );
  }

  return (
    <SettingsSection title="Code hosts" actions={addButton} className="mb-0">
      {content}
    </SettingsSection>
  );
}
