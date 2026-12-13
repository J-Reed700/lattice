import type * as Wire from '@/lib/bindings';

import type { DocumentSourceDto, DomainComparisonSpecDto } from '../api/reviewTypes';

/** What a review compares, as asked: refs, documents, folders, or change requests (§3). */
export type Comparison = DomainComparisonSpecDto;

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
  /**
   * Branch: take the files on disk as the branch's head, so a branch can be reviewed with the work not yet
   * committed to it, and edited (design §12.13). Only the checked-out branch has any, so this means nothing for
   * another.
   */
  includeWorktree: boolean;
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

/** The branch a branch review is compared against when none is named: the repository's setting, else the one found. */
export const defaultBranchOf = (repository: Wire.GitRepositoryDto): string | null =>
  repository.defaultBranch ?? repository.detectedDefaultBranch;

/** The name a range gives for the files on disk as its head. */
export const WORKTREE_HEAD = 'worktree';

/** The draft a new comparison starts from. */
export function newDraft(repository: Wire.GitRepositoryDto): ComparisonDraft {
  const head = currentHead(repository) ?? '';
  return { mode: 'uncommitted', untracked: true, head, base: '', commitsOn: head, commit: '', threeDot: true, includeWorktree: false };
}

/** Whether the files on disk can be taken as the head of a branch review: that branch is the one checked out. */
export const offersWorktree = (draft: ComparisonDraft, repository: Wire.GitRepositoryDto): boolean =>
  draft.head !== '' && draft.head === currentHead(repository);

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
      // The checked-out branch with the work on it is a branch review that includes the files on disk.
      if (spec.head === WORKTREE_HEAD && spec.threeDot) {
        return { ...fresh, mode: 'branch', base: spec.base === defaultBranchOf(repository) ? '' : spec.base, includeWorktree: true };
      }
      return { ...fresh, mode: 'range', head: spec.head, base: spec.base, threeDot: spec.threeDot };
    case 'change_request':
    case 'document':
    case 'document_comparison':
    case 'folder_baseline':
    case 'folder_comparison':
      return fresh;
  }
}

/**
 * The comparison the draft asks for, or `null` while a field its mode needs is empty. A branch with its
 * uncommitted work needs the repository, for the branch checked out and the one it is compared against.
 */
export function buildComparison(draft: ComparisonDraft, repository?: Wire.GitRepositoryDto): Comparison | null {
  const head = draft.head.trim();
  const base = draft.base.trim();
  const commit = draft.commit.trim();
  switch (draft.mode) {
    case 'uncommitted':
      return { mode: 'uncommitted', untracked: draft.untracked };
    case 'staged':
      return { mode: 'staged' };
    case 'branch': {
      if (head === '') return null;
      if (draft.includeWorktree && repository && offersWorktree(draft, repository)) {
        // A range names both ends, so the branch it is compared against has to be named too.
        const against = base === '' ? defaultBranchOf(repository) : base;
        return against === null ? null : { mode: 'range', base: against, head: WORKTREE_HEAD, threeDot: true };
      }
      return { mode: 'branch', head, base: base === '' ? null : base };
    }
    case 'commit':
      return commit === '' ? null : { mode: 'commit', commit };
    case 'range':
      return head === '' || base === '' ? null : { mode: 'range', base, head, threeDot: draft.threeDot };
  }
}

/** Human-readable name for a document source (file basename or library title). */
export function documentSourceLabel(source: DocumentSourceDto): string {
  if (source.kind === 'library') {
    const trimmed = source.title.trim();
    return trimmed !== '' ? trimmed : source.documentId;
  }
  return baseName(source.path);
}

/** Short summary of what a review inspects or compares, for toolbars and subtitles. */
export function describeComparison(spec: Comparison): string {
  switch (spec.mode) {
    case 'uncommitted':
      return 'Uncommitted changes';
    case 'staged':
      return 'Staged changes';
    case 'unstaged':
      return 'Unstaged changes';
    case 'branch':
      return spec.base ? `${spec.head} against ${spec.base}` : `Branch ${spec.head}`;
    case 'commit':
      return `Commit ${spec.commit.slice(0, 7)}`;
    case 'range':
      return `${spec.base} ${spec.threeDot ? '...' : '..'} ${spec.head}`;
    case 'change_request':
      return `${spec.project} #${spec.number}`;
    case 'document':
      return documentSourceLabel(spec.head);
    case 'document_comparison':
      return `${documentSourceLabel(spec.base)} → ${documentSourceLabel(spec.head)}`;
    case 'folder_baseline':
      return `${baseName(spec.root)} baseline`;
    case 'folder_comparison':
      return `${baseName(spec.baseRoot)} → ${baseName(spec.headRoot)}`;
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
    case 'document':
      return 'this document is empty';
    case 'document_comparison':
      return 'both versions have identical text';
    case 'folder_baseline':
      return 'this folder has no readable files yet';
    case 'folder_comparison':
      return 'both folders have identical files';
  }
}

/** The last segment of a path: a repository's name. */
export function baseName(path: string | null): string {
  const segments = (path ?? '').split(/[\\/]/).filter((segment) => segment !== '');
  return segments[segments.length - 1] ?? 'Repository';
}
