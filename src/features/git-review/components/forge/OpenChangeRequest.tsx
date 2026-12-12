import { useMemo, useState, type FormEvent } from 'react';

import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type * as Wire from '@/lib/bindings';

import { ChangeRequestPicker } from './ChangeRequestPicker';
import { ForgeHostsDialog } from './ForgeHostsDialog';
import { useForgeHosts, useForgeProjects, useOpenChangeRequest, type OpenTarget } from '../../api/forge';
import { classifyOpenFailure, hostOfLink, noHostConnected, parseOpenInput, type OpenFailure } from '../../model/forge';
import { EVERY_HOST_NAME, EVERY_NOUN_PLURAL, forgeLabels } from '../../model/forgeLabels';
import { reviewPath } from '../../model/paths';

export interface OpenChangeRequestProps {
  repository: Wire.GitRepositoryDto;
}

/** What each way of failing says first; the backend's own words follow. */
const HEADINGS: Record<OpenFailure, (host: string) => string | null> = {
  'no-host': (host) => `Lattice isn't connected to ${host}.`,
  'no-token': (host) => `There is no token for ${host} yet.`,
  'no-access': (host) => `${host} didn't let the token in.`,
  'not-found': () => 'That one could not be found.',
  other: () => null,
};

/** The configured host a link or a project names, by its name or one of its aliases. */
function findHost(hosts: readonly Wire.ForgeHostDto[], name: string | null): Wire.ForgeHostDto | undefined {
  return name === null ? undefined : hosts.find((host) => host.host === name || host.aliases.includes(name));
}

/**
 * The comparison picker's way to open a change request (design §11.8,
 * §12.9): paste its link, type its number for the repository's project, or
 * pick it from a list. It opens the change request's own review, or the one
 * that already exists, and goes there. A refusal says which of "not
 * connected", "no token", "no access" and "not found" it was, and the way to
 * mend the first three.
 */
export function OpenChangeRequest({ repository }: OpenChangeRequestProps) {
  const navigate = useAppNavigate();
  const hosts = useForgeHosts();
  const projects = useForgeProjects(repository.root);
  const open = useOpenChangeRequest();
  const [text, setText] = useState('');
  const [chosen, setChosen] = useState(0);
  const [managing, setManaging] = useState(false);
  /** The link or project the last try was for, to say which host it was about. */
  const [tried, setTried] = useState<string | null>(null);

  const parsed = useMemo(() => parseOpenInput(text), [text]);
  const connected = projects.data ?? [];
  const project = connected[Math.min(chosen, connected.length - 1)] ?? null;
  const nothingConnected = noHostConnected(hosts.data);

  const go = (target: OpenTarget, hostName: string | null) => {
    setTried(hostName);
    open.mutate({ target, root: repository.root }, { onSuccess: (review) => navigate(reviewPath(review.id)) });
  };

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (parsed.kind === 'url') go({ url: parsed.url }, hostOfLink(parsed.url));
    else if (parsed.kind === 'number' && project) {
      go({ ref: { host: project.host, project: project.path, number: parsed.number } }, project.host);
    }
  };

  // `null` is a host known not to be configured, `undefined` one that is not known yet.
  const triedHost = tried === null || hosts.data === undefined ? undefined : (findHost(hosts.data, tried) ?? null);
  const failure = open.error ? classifyOpenFailure(open.error, triedHost) : null;
  const heading = failure && tried !== null ? HEADINGS[failure](tried) : null;
  const canOpen = parsed.kind === 'url' || (parsed.kind === 'number' && project !== null);

  return (
    <div className="flex flex-col gap-3">
      {nothingConnected && (
        <p className="text-xs leading-relaxed text-text-muted">
          Connect {EVERY_HOST_NAME} to open its {EVERY_NOUN_PLURAL} here. Nothing is sent to a host until you do.
        </p>
      )}
      <form aria-label="Open a change request" onSubmit={submit} className="flex flex-col gap-2">
        <Input
          label="Link or number"
          value={text}
          placeholder={project ? `A link, or a number in ${project.path}` : 'A link to a change request'}
          autoComplete="off"
          spellCheck={false}
          disabled={open.isPending}
          error={parsed.kind === 'invalid' ? 'That is neither a link nor a number.' : undefined}
          onChange={(event) => {
            setText(event.target.value);
            open.reset();
          }}
        />
        {connected.length > 1 && parsed.kind === 'number' && (
          <label className="flex flex-col gap-1 text-xs text-text-secondary">
            Project
            <select
              value={chosen}
              onChange={(event) => setChosen(Number(event.target.value))}
              className="h-8 rounded-lg border border-border-default bg-surface px-2 text-ui text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              {connected.map((candidate, at) => (
                <option key={`${candidate.host}/${candidate.path}`} value={at}>
                  {candidate.path} on {candidate.host}
                </option>
              ))}
            </select>
          </label>
        )}
        {parsed.kind === 'number' && project === null && (
          <p className="text-xs text-text-muted">
            None of this repository&apos;s remotes is on a host you&apos;ve connected, so a number has nowhere to point. Paste a link instead.
          </p>
        )}
        <div className="flex items-center gap-2">
          <Button type="submit" size="sm" disabled={!canOpen || open.isPending}>
            {open.isPending ? 'Opening…' : 'Open'}
          </Button>
          <Button type="button" size="sm" variant="ghost" onClick={() => setManaging(true)}>
            Code hosts…
          </Button>
        </div>
      </form>

      {open.error && (
        <div role="alert" className="flex flex-col gap-1 text-xs text-danger-fg">
          {heading && <p className="font-medium">{heading}</p>}
          <p>{open.error.message}</p>
          {(failure === 'no-host' || failure === 'no-token' || failure === 'no-access') && (
            <Button type="button" size="sm" variant="outline" className="self-start" onClick={() => setManaging(true)}>
              {failure === 'no-host' ? 'Add the host…' : 'Open code hosts…'}
            </Button>
          )}
        </div>
      )}

      {project && (
        <section aria-label={`Open ${forgeLabels(project.kind).nounPlural} in ${project.path}`} className="flex flex-col gap-1.5">
          {connected.length === 1 && <p className="text-xs text-text-muted">{project.path}</p>}
          <ChangeRequestPicker
            project={project}
            disabled={open.isPending}
            onPick={(summary) => go({ ref: summary.ref }, summary.ref.host)}
          />
        </section>
      )}

      {managing && <ForgeHostsDialog onClose={() => setManaging(false)} />}
    </div>
  );
}
