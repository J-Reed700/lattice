import { useMemo, useState } from 'react';

import { SearchableSelect, type SearchableOption } from '@/components/ui/SearchableSelect';

import { typedRevision } from './RefSelect';
import { useCommits } from '../api/queries';
import { whenAgo } from '../model/format';

export interface CommitSelectProps {
  root: string;
  /** The ref whose history is listed. */
  on: string;
  /** A commit's full id, or any revision typed. */
  value: string;
  onValueChange: (value: string) => void;
}

/**
 * Picks a commit from the recent history of a ref. The comparison keeps the
 * commit's whole id: a short one can become ambiguous as the repository
 * grows, and a review is kept. An older commit, or any other revision, is
 * typed and chosen as typed.
 */
export function CommitSelect({ root, on, value, onValueChange }: CommitSelectProps) {
  const [search, setSearch] = useState('');
  const commits = useCommits(root, on);
  const options = useMemo(() => {
    const listed = new Map<string, SearchableOption>();
    for (const commit of commits.data ?? []) {
      listed.set(commit.id, {
        value: commit.id,
        label: commit.subject,
        description: `${commit.shortId} · ${commit.author} · ${whenAgo(commit.authoredAt)}`,
        keywords: [commit.shortId, commit.author],
      });
    }
    if (value !== '' && !listed.has(value)) listed.set(value, { value, label: value });
    const typed = typedRevision(search, listed);
    return [...listed.values(), ...(typed ? [typed] : [])];
  }, [commits.data, search, value]);

  return (
    <div className="flex min-w-0 flex-col gap-1.5">
      <span aria-hidden="true" className="text-xs font-medium text-text-secondary">
        Commit
      </span>
      <SearchableSelect
        label="Commit"
        value={value}
        options={options}
        onValueChange={onValueChange}
        onSearchChange={setSearch}
        disabled={commits.isLoading}
        placeholder={commits.isLoading ? 'Loading…' : 'Choose a commit…'}
        searchPlaceholder="Search by message or author, or type any revision…"
        emptyMessage={commits.isError ? `The commits couldn't be listed: ${commits.error.message}` : 'No commit matches.'}
      />
    </div>
  );
}
