import { useMemo, useState } from 'react';

import { Cloud, GitBranch, Tag } from 'lucide-react';

import { SearchableSelect, type SearchableOption } from '@/components/ui/SearchableSelect';
import { useDebounce } from '@/hooks/useDebounce';
import type * as Wire from '@/lib/bindings';

import { useRefs } from '../api/queries';

const KIND_ICON = { local: GitBranch, remote: Cloud, tag: Tag } as const;

/** How long typing pauses before the repository is asked what matches. */
const SEARCH_DELAY_MS = 200;

/** "Fix the parser · 3 ahead, 1 behind": what a ref points at and how far it is from the default branch. */
function describeRef(ref: Wire.RefSummaryDto): string {
  const distance = [
    ref.aheadOfDefault ? `${ref.aheadOfDefault} ahead` : null,
    ref.behindDefault ? `${ref.behindDefault} behind` : null,
  ].filter((part): part is string => part !== null);
  return [ref.subject, distance.join(', ')].filter((part) => part !== '').join(' · ');
}

/**
 * What was typed, as a choice of its own: git names more than a list holds
 * (`HEAD~3`, an id prefix, a ref past the ones listed). `null` when it is
 * nothing, or already one of `taken`.
 */
export function typedRevision(search: string, taken: ReadonlyMap<string, unknown>): SearchableOption | null {
  const typed = search.trim();
  if (typed === '' || taken.has(typed)) return null;
  return { value: typed, label: `Use “${typed}”`, description: 'Any branch, tag, commit or revision git can name' };
}

export interface RefSelectProps {
  root: string;
  label: string;
  value: string;
  onValueChange: (value: string) => void;
  /** An empty choice with these words ("Default branch"), for a field that may be left unset. */
  unset?: { label: string; description: string };
}

/**
 * Picks a branch, a remote branch or a tag of the repository. What is typed
 * is asked of the repository, so a ref past the first few hundred is found;
 * a name that is not among the answers (`HEAD`, `HEAD~2`, a commit) stays
 * selectable as typed.
 */
export function RefSelect({ root, label, value, onValueChange, unset }: RefSelectProps) {
  const [search, setSearch] = useState('');
  const query = useDebounce(search.trim(), SEARCH_DELAY_MS);
  const refs = useRefs(root, query);
  const options = useMemo(() => {
    const listed = new Map<string, SearchableOption>();
    for (const ref of refs.data ?? []) {
      const Icon = KIND_ICON[ref.kind];
      // A branch and a tag may share a name; the first listed is the one a name picks.
      if (!listed.has(ref.short)) {
        listed.set(ref.short, {
          value: ref.short,
          label: ref.short,
          description: describeRef(ref),
          keywords: [ref.name, ref.kind],
          indicator: <Icon size={14} aria-hidden="true" />,
        });
      }
    }
    if (value !== '' && !listed.has(value)) listed.set(value, { value, label: value });
    const typed = typedRevision(search, listed);
    const first = unset ? [{ value: '', label: unset.label, description: unset.description }] : [];
    return [...first, ...listed.values(), ...(typed ? [typed] : [])];
  }, [refs.data, search, unset, value]);

  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <span aria-hidden="true" className="text-xs font-medium text-text-secondary">
        {label}
      </span>
      <SearchableSelect
        label={label}
        value={value}
        options={options}
        onValueChange={onValueChange}
        onSearchChange={setSearch}
        disabled={refs.isLoading}
        placeholder={refs.isLoading ? 'Loading…' : 'Choose a branch or tag…'}
        searchPlaceholder="Search branches, remote branches and tags…"
        emptyMessage={refs.isError ? `The refs couldn't be listed: ${refs.error.message}` : 'No branch or tag matches.'}
      />
    </div>
  );
}
