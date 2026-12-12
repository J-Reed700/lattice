import { useId, useMemo, useState, type ReactNode } from 'react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/Checkbox';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import type * as Wire from '@/lib/bindings';

import { CommitSelect } from './CommitSelect';
import { OpenChangeRequest } from './forge/OpenChangeRequest';
import { RefSelect } from './RefSelect';
import { useForgeHosts, useForgeProjects } from '../api/forge';
import {
  buildComparison,
  COMPARISON_MODES,
  draftFromSpec,
  newDraft,
  offersWorktree,
  type Comparison,
  type ComparisonDraft,
  type ComparisonMode,
} from '../model/comparison';
import { noHostConnected } from '../model/forge';

const DEFAULT_BASE = { label: 'Default branch', description: 'The merge base with it, so only what the branch added shows' };

/** The tab that opens a change request from its host rather than comparing refs. */
const REQUEST_TAB = { id: 'change_request', label: 'Change request' } as const;
type Tab = ComparisonMode | typeof REQUEST_TAB.id;

export interface ComparisonPickerProps {
  repository: Wire.GitRepositoryDto;
  /** The comparison being changed; without one, the picker starts from uncommitted changes. */
  value?: Comparison | null;
  submitLabel: string;
  /** The apply is running. */
  pending?: boolean;
  /** Why the last apply failed, in the backend's words; it stays until the person changes something. */
  error?: string | null;
  onApply: (comparison: Comparison) => void;
}

function Note({ children }: { children: ReactNode }) {
  return <p className="text-xs leading-relaxed text-text-muted">{children}</p>;
}

/**
 * What to compare: uncommitted changes, what is staged, a branch against its
 * base, one commit, or any range. It builds the comparison as asked, refs and
 * modes, and leaves resolving it to the backend, whose refusal ("Pick a
 * branch other than main") shows under the form.
 */
export function ComparisonPicker({ repository, value = null, submitLabel, pending = false, error = null, onApply }: ComparisonPickerProps) {
  const ids = useId();
  const [draft, setDraft] = useState<ComparisonDraft>(() => (value ? draftFromSpec(value, repository) : newDraft(repository)));
  /** The person has changed something since the last apply, so its error is out of date. */
  const [edited, setEdited] = useState(false);
  const comparison = buildComparison(draft, repository);
  const { root } = repository;
  // A change request is opened from its host: offered where the repository's remotes are on one Lattice is connected to,
  // and where nothing is connected yet, so the way in is there to find.
  const projects = useForgeProjects(root);
  const hosts = useForgeHosts();
  const offersRequests = (projects.data?.length ?? 0) > 0 || noHostConnected(hosts.data);
  const [requesting, setRequesting] = useState(false);
  const tab: Tab = requesting && offersRequests ? REQUEST_TAB.id : draft.mode;
  const tabs = useMemo(() => (offersRequests ? [...COMPARISON_MODES, REQUEST_TAB] : COMPARISON_MODES), [offersRequests]);

  const change = (patch: Partial<ComparisonDraft>) => {
    setDraft((current) => ({ ...current, ...patch }));
    setEdited(true);
  };

  return (
    <div className="flex flex-col gap-4">
      <NavigationTabs<Tab>
        label="What to compare"
        appearance="segmented"
        idPrefix={ids}
        value={tab}
        options={tabs}
        onValueChange={(next) => {
          setRequesting(next === REQUEST_TAB.id);
          if (next !== REQUEST_TAB.id) change({ mode: next });
        }}
      />

      <div role="tabpanel" aria-labelledby={`${ids}-${tab}`} className="flex min-h-[88px] flex-col gap-3">
        {tab === REQUEST_TAB.id && <OpenChangeRequest repository={repository} />}
        {tab === 'uncommitted' && (
          <>
            <Note>Everything that differs from the last commit, staged or not.</Note>
            <Checkbox
              label="Include files git doesn't track yet"
              checked={draft.untracked}
              onCheckedChange={(untracked) => change({ untracked })}
            />
          </>
        )}
        {tab === 'staged' && <Note>What is staged for the next commit, against the last commit.</Note>}
        {tab === 'branch' && (
          <>
            <RefSelect root={root} label="Branch" value={draft.head} onValueChange={(head) => change({ head })} />
            <RefSelect
              root={root}
              label="Compared against"
              value={draft.base}
              unset={DEFAULT_BASE}
              onValueChange={(base) => change({ base })}
            />
            {offersWorktree(draft, repository) && (
              <Checkbox
                label="Include my uncommitted changes"
                description="Reads the files on disk, not just the last commit, so you can review the branch as it stands and fix what you find before you share it."
                checked={draft.includeWorktree}
                onCheckedChange={(includeWorktree) => change({ includeWorktree })}
              />
            )}
          </>
        )}
        {tab === 'commit' && (
          <>
            <RefSelect
              root={root}
              label="Commits on"
              value={draft.commitsOn}
              onValueChange={(commitsOn) => change({ commitsOn, commit: '' })}
            />
            <CommitSelect root={root} on={draft.commitsOn} value={draft.commit} onValueChange={(commit) => change({ commit })} />
          </>
        )}
        {tab === 'range' && (
          <>
            <RefSelect root={root} label="From" value={draft.base} onValueChange={(base) => change({ base })} />
            <RefSelect root={root} label="To" value={draft.head} onValueChange={(head) => change({ head })} />
            <Checkbox
              label="From where the two meet"
              description="Compares To with the commit both share with From, so what landed on From since doesn't show."
              checked={draft.threeDot}
              onCheckedChange={(threeDot) => change({ threeDot })}
            />
          </>
        )}
      </div>

      {tab !== REQUEST_TAB.id && error && !edited && (
        <p role="alert" className="text-xs text-danger-fg">
          {error}
        </p>
      )}

      {tab !== REQUEST_TAB.id && (
        <div className="flex justify-end">
          <Button
            type="button"
            disabled={comparison === null || pending}
            onClick={() => {
              if (!comparison) return;
              setEdited(false);
              onApply(comparison);
            }}
          >
            {pending ? 'Working…' : submitLabel}
          </Button>
        </div>
      )}
    </div>
  );
}
