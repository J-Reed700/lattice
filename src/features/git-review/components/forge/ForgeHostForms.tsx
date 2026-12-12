import { useState, type FormEvent } from 'react';

import { KeyRound } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { normalizeHost, parseAliases } from '../../model/forge';
import { DEFAULT_SELF_HOSTED_KIND, forgeLabels, SELF_HOSTED_KINDS } from '../../model/forgeLabels';

/**
 * What a token needs and where to make one, in the words of the host it is
 * for (design §11.8). The words come from the label table; this knows no forge.
 */
export function TokenGuide({ kind }: { kind: Wire.ForgeKindDto }) {
  const guide = forgeLabels(kind).token;
  if (!guide) return null;
  return (
    <div className="flex flex-col gap-1 text-xs leading-relaxed text-text-muted">
      <p>
        Make a {guide.name}: {guide.where}. It needs:
      </p>
      <ul className="list-disc pl-4">
        {guide.scopes.map((scope) => (
          <li key={scope}>{scope}</li>
        ))}
      </ul>
      <p>{guide.readOnly}</p>
    </div>
  );
}

export interface TokenFormProps {
  host: string;
  kind: Wire.ForgeKindDto;
  submitLabel: string;
  pending: boolean;
  /** What the last try ended in, in the backend's words. */
  error: string | null;
  onSubmit: (token: string) => void;
  onCancel: () => void;
}

/** Pasting a token: it goes to the keychain and is never shown again. */
export function TokenForm({ host, kind, submitLabel, pending, error, onSubmit, onCancel }: TokenFormProps) {
  const [token, setToken] = useState('');
  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (token.trim() !== '' && !pending) onSubmit(token.trim());
  };
  return (
    <form aria-label={`Token for ${host}`} onSubmit={submit} className="flex flex-col gap-2">
      <TokenGuide kind={kind} />
      <Input
        label="Token"
        type="password"
        value={token}
        autoComplete="off"
        spellCheck={false}
        disabled={pending}
        helperText="Kept in your keychain. Lattice never shows it again and never stores it anywhere else."
        onChange={(event) => setToken(event.target.value)}
      />
      {error && (
        <p role="alert" className="text-xs text-danger-fg">
          {error}
        </p>
      )}
      <div className="flex gap-2">
        <Button type="submit" size="sm" disabled={pending || token.trim() === ''}>
          <KeyRound aria-hidden="true" />
          {pending ? 'Checking…' : submitLabel}
        </Button>
        <Button type="button" size="sm" variant="ghost" disabled={pending} onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}

export interface AddHostFormProps {
  pending: boolean;
  error: string | null;
  onSubmit: (host: { host: string; kind: Wire.ForgeKindDto; apiBase: string | null; aliases: string[]; token: string }) => void;
  onCancel: () => void;
}

/** A host of your own, by its address, its kind and a token. */
export function AddHostForm({ pending, error, onSubmit, onCancel }: AddHostFormProps) {
  const [host, setHost] = useState('');
  const [kind, setKind] = useState<Wire.ForgeKindDto>(DEFAULT_SELF_HOSTED_KIND);
  const [token, setToken] = useState('');
  const [apiBase, setApiBase] = useState('');
  const [aliases, setAliases] = useState('');
  const name = normalizeHost(host);

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (name === '' || token.trim() === '' || pending) return;
    onSubmit({
      host: name,
      kind,
      apiBase: apiBase.trim() === '' ? null : apiBase.trim(),
      aliases: parseAliases(aliases),
      token: token.trim(),
    });
  };

  return (
    <form aria-label="Add a code host" onSubmit={submit} className="flex flex-col gap-3 rounded-lg border border-border-subtle p-3">
      <Input
        label="Host"
        value={host}
        placeholder="git.example.com"
        autoComplete="off"
        spellCheck={false}
        disabled={pending}
        helperText="The address you sign in at. A link is fine, Lattice keeps only the host."
        onChange={(event) => setHost(event.target.value)}
      />
      <div role="group" aria-label="Kind of host" className="flex flex-wrap gap-1">
        {SELF_HOSTED_KINDS.map((option) => (
          <button
            key={option.kind}
            type="button"
            aria-pressed={kind === option.kind}
            disabled={pending}
            onClick={() => setKind(option.kind)}
            className={cn(
              'h-7 rounded-md border px-2.5 text-xs transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
              kind === option.kind
                ? 'border-accent bg-accent-muted text-accent'
                : 'border-border-subtle text-text-secondary hover:bg-surface-raised hover:text-text-primary',
            )}
          >
            {option.label}
          </button>
        ))}
      </div>
      <TokenGuide kind={kind} />
      <Input
        label="Token"
        type="password"
        value={token}
        autoComplete="off"
        spellCheck={false}
        disabled={pending}
        helperText="Kept in your keychain. Lattice never shows it again and never stores it anywhere else."
        onChange={(event) => setToken(event.target.value)}
      />
      <details className="text-xs text-text-secondary">
        <summary className="cursor-pointer rounded-sm focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring">
          More about this host
        </summary>
        <div className="mt-2 flex flex-col gap-2">
          <Input
            label="API address"
            value={apiBase}
            placeholder="Left empty, Lattice works it out from the host"
            spellCheck={false}
            disabled={pending}
            onChange={(event) => setApiBase(event.target.value)}
          />
          <Input
            label="Also known as"
            value={aliases}
            placeholder="git-work, git.internal"
            spellCheck={false}
            disabled={pending}
            helperText="Other names your git remotes use for this host, as in your SSH config. Separate them with commas."
            onChange={(event) => setAliases(event.target.value)}
          />
        </div>
      </details>
      {error && (
        <p role="alert" className="text-xs text-danger-fg">
          {error}
        </p>
      )}
      <div className="flex gap-2">
        <Button type="submit" size="sm" disabled={pending || name === '' || token.trim() === ''}>
          {pending ? 'Checking…' : 'Add and check'}
        </Button>
        <Button type="button" size="sm" variant="ghost" disabled={pending} onClick={onCancel}>
          Cancel
        </Button>
      </div>
    </form>
  );
}
