import { describe, expect, it } from 'vitest';

import type * as Wire from '@/lib/bindings';

import {
  baseName,
  buildComparison,
  currentHead,
  describeNoChanges,
  draftFromSpec,
  newDraft,
  shortRefName,
  type Comparison,
  type ComparisonDraft,
} from '../comparison';

const repository = (head: Wire.HeadStateDto): Wire.GitRepositoryDto => ({
  root: '/code/lattice',
  name: 'lattice',
  head,
  defaultBranch: 'main',
  detectedDefaultBranch: 'main',
  objectFormat: 'sha1',
});

const ON_FEATURE = repository({ kind: 'branch', name: 'feat/review', commit: 'a'.repeat(40) });
const draft = (patch: Partial<ComparisonDraft>): ComparisonDraft => ({ ...newDraft(ON_FEATURE), ...patch });

describe('building the comparison a mode asks for', () => {
  it('uncommitted carries the untracked switch', () => {
    expect(buildComparison(draft({ mode: 'uncommitted', untracked: true }))).toEqual({ mode: 'uncommitted', untracked: true });
    expect(buildComparison(draft({ mode: 'uncommitted', untracked: false }))).toEqual({ mode: 'uncommitted', untracked: false });
  });

  it('staged asks for nothing more', () => {
    expect(buildComparison(draft({ mode: 'staged' }))).toEqual({ mode: 'staged' });
  });

  it('branch names its head, and its base only when one was chosen', () => {
    expect(buildComparison(draft({ mode: 'branch', head: 'feat/x', base: '' }))).toEqual({ mode: 'branch', head: 'feat/x', base: null });
    expect(buildComparison(draft({ mode: 'branch', head: 'feat/x', base: ' develop ' }))).toEqual({ mode: 'branch', head: 'feat/x', base: 'develop' });
  });

  it('commit names the commit', () => {
    expect(buildComparison(draft({ mode: 'commit', commit: 'abc1234' }))).toEqual({ mode: 'commit', commit: 'abc1234' });
  });

  it('range names both ends and whether to start where they meet', () => {
    expect(buildComparison(draft({ mode: 'range', base: 'v1', head: 'v2', threeDot: true }))).toEqual({
      mode: 'range',
      base: 'v1',
      head: 'v2',
      threeDot: true,
    });
    expect(buildComparison(draft({ mode: 'range', base: 'v1', head: 'v2', threeDot: false }))).toMatchObject({ threeDot: false });
  });

  it('asks for nothing while a field its mode needs is empty', () => {
    expect(buildComparison(draft({ mode: 'branch', head: '  ' }))).toBeNull();
    expect(buildComparison(draft({ mode: 'commit', commit: '' }))).toBeNull();
    expect(buildComparison(draft({ mode: 'range', base: '', head: 'v2' }))).toBeNull();
    expect(buildComparison(draft({ mode: 'range', base: 'v1', head: '' }))).toBeNull();
  });
});

describe('starting a draft', () => {
  it('opens on uncommitted changes with the checked-out branch ready for the other modes', () => {
    expect(newDraft(ON_FEATURE)).toEqual({
      mode: 'uncommitted',
      untracked: true,
      head: 'feat/review',
      base: '',
      commitsOn: 'feat/review',
      commit: '',
      threeDot: true,
    });
  });

  it('names a detached head HEAD, and an unborn branch nothing', () => {
    expect(currentHead(repository({ kind: 'detached', commit: 'b'.repeat(40) }))).toBe('HEAD');
    expect(currentHead(repository({ kind: 'unborn', name: 'main' }))).toBeNull();
    expect(newDraft(repository({ kind: 'unborn', name: 'main' })).head).toBe('');
  });

  it.each<[Comparison, Partial<ComparisonDraft>]>([
    [{ mode: 'uncommitted', untracked: false }, { mode: 'uncommitted', untracked: false }],
    [{ mode: 'unstaged', untracked: true }, { mode: 'uncommitted', untracked: true }],
    [{ mode: 'staged' }, { mode: 'staged' }],
    [{ mode: 'branch', head: 'feat/x', base: 'develop' }, { mode: 'branch', head: 'feat/x', base: 'develop' }],
    [{ mode: 'branch', head: 'feat/x', base: null }, { mode: 'branch', head: 'feat/x', base: '' }],
    [{ mode: 'commit', commit: 'abc1234' }, { mode: 'commit', commit: 'abc1234' }],
    [{ mode: 'range', base: 'v1', head: 'v2', threeDot: false }, { mode: 'range', base: 'v1', head: 'v2', threeDot: false }],
  ])('edits %j as the same comparison', (spec, expected) => {
    expect(draftFromSpec(spec, ON_FEATURE)).toMatchObject(expected);
    // Asking for what was opened gives back what it was, bar a mode the picker does not offer.
    if (spec.mode !== 'unstaged') expect(buildComparison(draftFromSpec(spec, ON_FEATURE))).toEqual(spec);
  });

  it('opens a change request as a fresh draft: the picker cannot edit one', () => {
    expect(draftFromSpec({ mode: 'change_request', host: 'github.com', project: 'o/r', number: 4 }, ON_FEATURE)).toEqual(newDraft(ON_FEATURE));
  });
});

describe('words for a comparison that shows nothing', () => {
  it.each<[Comparison, string]>([
    [{ mode: 'uncommitted', untracked: true }, 'the working tree matches HEAD'],
    [{ mode: 'staged' }, 'nothing is staged'],
    [{ mode: 'unstaged', untracked: true }, 'the working tree matches the index'],
    [{ mode: 'branch', head: 'feat/x', base: 'develop' }, 'feat/x has no changes against develop'],
    [{ mode: 'branch', head: 'feat/x', base: null }, 'feat/x has no changes against its base'],
    [{ mode: 'commit', commit: 'abc' }, 'this commit changes no files'],
    [{ mode: 'range', base: 'a', head: 'b', threeDot: true }, 'the two ends of this range have the same files'],
    [{ mode: 'change_request', host: 'github.com', project: 'o/r', number: 1 }, 'this change request changes no files'],
  ])('%j: %s', (spec, words) => {
    expect(describeNoChanges(spec)).toBe(words);
  });
});

describe('names', () => {
  it('shortens a full ref name and leaves a short one', () => {
    expect(shortRefName('refs/heads/feat/x')).toBe('feat/x');
    expect(shortRefName('refs/remotes/origin/main')).toBe('origin/main');
    expect(shortRefName('refs/tags/v1.0')).toBe('v1.0');
    expect(shortRefName('main')).toBe('main');
  });

  it('names a repository by its folder', () => {
    expect(baseName('/Users/me/code/lattice')).toBe('lattice');
    expect(baseName('C:\\code\\lattice\\')).toBe('lattice');
    expect(baseName(null)).toBe('Repository');
  });
});
