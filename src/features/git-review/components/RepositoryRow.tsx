import { useState } from 'react';

import { ChevronDown, Folder, GitBranch, GitCompareArrows } from 'lucide-react';

import { Button } from '@/components/ui/button';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { ComparisonPicker } from './ComparisonPicker';
import { useStartReview } from '../hooks/useStartReview';
import { currentHead, shortRefName, type Comparison } from '../model/comparison';

/** Where the repository's head is, in words. */
function describeHead(head: Wire.HeadStateDto): string {
  switch (head.kind) {
    case 'branch':
      return `On ${shortRefName(head.name)}`;
    case 'detached':
      return `Detached at ${head.commit.slice(0, 7)}`;
    case 'unborn':
      return 'No commits yet';
  }
}

export interface RepositoryRowProps {
  repository: Wire.GitRepositoryDto;
  /** Open with the comparison picker showing: the repository was asked for by name. */
  expanded?: boolean;
}

/**
 * A repository on the start screen, with one click each for the two reviews
 * most often wanted, and the comparison picker for any other. The backend
 * refuses what it can't compare ("Pick a branch other than main"), and says
 * so under the buttons.
 */
export function RepositoryRow({ repository, expanded = false }: RepositoryRowProps) {
  const { start, starting } = useStartReview();
  const [picking, setPicking] = useState(expanded);
  const [error, setError] = useState<string | null>(null);
  const head = currentHead(repository);

  const begin = async (comparison: Comparison) => {
    setError(null);
    try {
      await start(repository.root, comparison);
    } catch (failure) {
      setError(failure instanceof Error ? failure.message : String(failure));
    }
  };

  const reviewBranch = () => {
    if (head !== null) void begin({ mode: 'branch', head, base: null });
  };

  return (
    <li className="flex flex-col gap-3 border-b border-border-subtle py-3.5">
      <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
        <span
          aria-hidden="true"
          className="flex h-9 w-9 shrink-0 items-center justify-center rounded-lg bg-surface-sunken text-text-muted ring-1 ring-inset ring-border-subtle"
        >
          <Folder className="h-[18px] w-[18px]" strokeWidth={1.5} />
        </span>
        <div className="min-w-0 flex-1 basis-56">
          <p className="truncate font-sans text-[14.5px] font-semibold leading-snug tracking-[-0.02em] text-text-primary">
            {repository.name}
          </p>
          <p className="mt-0.5 truncate text-xs text-text-muted" title={repository.root}>
            {describeHead(repository.head)} · {repository.root}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-1.5">
          <Button type="button" size="sm" disabled={starting} onClick={() => void begin({ mode: 'uncommitted', untracked: true })}>
            <GitCompareArrows aria-hidden="true" />
            Review uncommitted changes
          </Button>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={starting || head === null}
            title={head === null ? 'There is no branch to review yet: the repository has no commits.' : undefined}
            onClick={reviewBranch}
          >
            <GitBranch aria-hidden="true" />
            Review this branch
          </Button>
          <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-subtle" />
          <Button
            type="button"
            variant="ghost"
            size="sm"
            aria-expanded={picking}
            aria-label={`Compare something else in ${repository.name}`}
            onClick={() => setPicking((open) => !open)}
          >
            Something else
            <ChevronDown aria-hidden="true" className={cn('transition-transform duration-fast', picking && 'rotate-180')} />
          </Button>
        </div>
      </div>
      {error && !picking && (
        <p role="alert" className="text-xs text-danger-fg">
          {error}
        </p>
      )}
      {picking && (
        <div className="max-w-[32rem] rounded-xl border border-border-subtle bg-surface p-4">
          <ComparisonPicker
            repository={repository}
            submitLabel="Start review"
            pending={starting}
            error={error}
            onApply={(comparison) => void begin(comparison)}
          />
        </div>
      )}
    </li>
  );
}
