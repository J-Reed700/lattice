import type * as Wire from '@/lib/bindings';

/** What a review compares, as asked: refs and modes, never object ids (§3). */
export type Comparison = Wire.ComparisonSpecDto;

/** The modes the picker offers, in its tab order. */
export type ComparisonMode = 'uncommitted' | 'staged' | 'branch' | 'commit' | 'range';

export const COMPARISON_MODES: ReadonlyArray<{ id: ComparisonMode; label: string }> = [
  { id: 'uncommitted', label: 'Uncommitted' },
  { id: 'staged', label: 'Staged' },
  { id: 'branch', label: 'Branch' },
  { id: 'commit', label: 'Commit' },
  { id: 'range', label: 'Range' },
];

/** Everything the picker's fields hold; each mode reads the fields it needs. */
export interface ComparisonDraft {
  mode: ComparisonMode;
  /** Uncommitted: count files git doesn't track yet. */
  untracked: boolean;
  /** Branch: the branch under review. Range: the newer end. */
  head: string;
  /** Branch: what it is compared against; empty means the repository's default branch. Range: the older end. */
  base: string;
  /** Commit: the ref whose history the commit is picked from. */
  commitsOn: string;
  commit: string;
  /** Range: compare from the merge base of the two, as GitHub does. */
  threeDot: boolean;
}

const REF_PREFIXES = ['refs/heads/', 'refs/remotes/', 'refs/tags/'];

/** A ref as people write it: `refs/heads/main` is `main`. */
export function shortRefName(name: string): string {
  const prefix = REF_PREFIXES.find((candidate) => name.startsWith(candidate));
  return prefix ? name.slice(prefix.length) : name;
}

/**
 * What names the checked-out head in a comparison: the branch, or `HEAD` when
 * detached. An unborn branch has no commit to compare yet, so it names nothing.
 */
export function currentHead(repository: Wire.GitRepositoryDto): string | null {
  switch (repository.head.kind) {
    case 'branch':
      return shortRefName(repository.head.name);
    case 'detached':
      return 'HEAD';
    case 'unborn':
      return null;
  }
}

/** The draft a new comparison starts from. */
export function newDraft(repository: Wire.GitRepositoryDto): ComparisonDraft {
  const head = currentHead(repository) ?? '';
  return { mode: 'uncommitted', untracked: true, head, base: '', commitsOn: head, commit: '', threeDot: true };
}

/** The draft that edits `spec`. A mode the picker doesn't offer opens as the closest one it does. */
export function draftFromSpec(spec: Comparison, repository: Wire.GitRepositoryDto): ComparisonDraft {
  const fresh = newDraft(repository);
  switch (spec.mode) {
    case 'uncommitted':
    case 'unstaged':
      return { ...fresh, mode: 'uncommitted', untracked: spec.untracked };
    case 'staged':
      return { ...fresh, mode: 'staged' };
    case 'branch':
      return { ...fresh, mode: 'branch', head: spec.head, base: spec.base ?? '' };
    case 'commit':
      return { ...fresh, mode: 'commit', commit: spec.commit };
    case 'range':
      return { ...fresh, mode: 'range', head: spec.head, base: spec.base, threeDot: spec.threeDot };
    case 'change_request':
      return fresh;
  }
}

/** The comparison the draft asks for, or `null` while a field its mode needs is empty. */
export function buildComparison(draft: ComparisonDraft): Comparison | null {
  const head = draft.head.trim();
  const base = draft.base.trim();
  const commit = draft.commit.trim();
  switch (draft.mode) {
    case 'uncommitted':
      return { mode: 'uncommitted', untracked: draft.untracked };
    case 'staged':
      return { mode: 'staged' };
    case 'branch':
      return head === '' ? null : { mode: 'branch', head, base: base === '' ? null : base };
    case 'commit':
      return commit === '' ? null : { mode: 'commit', commit };
    case 'range':
      return head === '' || base === '' ? null : { mode: 'range', base, head, threeDot: draft.threeDot };
  }
}

/** Why a comparison shows nothing, for a review whose file list is empty. */
export function describeNoChanges(spec: Comparison): string {
  switch (spec.mode) {
    case 'uncommitted':
      return 'the working tree matches HEAD';
    case 'staged':
      return 'nothing is staged';
    case 'unstaged':
      return 'the working tree matches the index';
    case 'branch':
      return `${spec.head} has no changes against ${spec.base ?? 'its base'}`;
    case 'commit':
      return 'this commit changes no files';
    case 'range':
      return 'the two ends of this range have the same files';
    case 'change_request':
      return 'this change request changes no files';
  }
}

/** The last segment of a path: a repository's name. */
export function baseName(path: string | null): string {
  const segments = (path ?? '').split(/[\\/]/).filter((segment) => segment !== '');
  return segments[segments.length - 1] ?? 'Repository';
}
