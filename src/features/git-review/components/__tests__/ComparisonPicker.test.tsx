import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { commitFixture, ok, refFixture, repositoryFixture, ROOT } from '../../__tests__/fixtures';
import { ComparisonPicker, type ComparisonPickerProps } from '../ComparisonPicker';

import type { Comparison } from '../../model/comparison';

const refs = [
  refFixture('feat/review', { aheadOfDefault: 3, behindDefault: 1 }),
  refFixture('develop'),
  refFixture('main'),
  refFixture('origin/main', { kind: 'remote', name: 'refs/remotes/origin/main' }),
  refFixture('v1.0', { kind: 'tag', name: 'refs/tags/v1.0' }),
];

function renderPicker(props: Partial<ComparisonPickerProps> = {}) {
  const onApply = vi.fn<(comparison: Comparison) => void>();
  const gitReviewListRefs = vi.fn().mockResolvedValue(ok(refs));
  const gitReviewListCommits = vi.fn().mockResolvedValue(ok([commitFixture('3f2a9c1', 'Fix the parser'), commitFixture('9d8e7f6', 'Add the strip')]));
  renderWithApi(<ComparisonPicker repository={repositoryFixture()} submitLabel="Compare" onApply={onApply} {...props} />, {
    gitReviewListRefs,
    gitReviewListCommits,
  });
  return { onApply, gitReviewListRefs, gitReviewListCommits, user: userEvent.setup() };
}

/** Opens a ref or commit picker and takes the option with this name. */
async function choose(user: ReturnType<typeof userEvent.setup>, picker: string, option: RegExp | string) {
  const trigger = screen.getByRole('combobox', { name: picker });
  await waitFor(() => expect(trigger).toBeEnabled());
  await user.click(trigger);
  await user.click(await screen.findByRole('option', { name: option }));
}

const apply = (user: ReturnType<typeof userEvent.setup>) => user.click(screen.getByRole('button', { name: 'Compare' }));

describe('each mode builds the comparison it names', () => {
  it('uncommitted changes, with the files git does not track yet', async () => {
    const { onApply, user } = renderPicker();
    expect(screen.getByRole('checkbox', { name: /Include files git doesn't track yet/ })).toBeChecked();
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'uncommitted', untracked: true });

    await user.click(screen.getByRole('checkbox', { name: /Include files git doesn't track yet/ }));
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'uncommitted', untracked: false });
  });

  it('staged changes', async () => {
    const { onApply, user } = renderPicker();
    await user.click(screen.getByRole('tab', { name: 'Staged' }));
    expect(screen.getByText(/What is staged for the next commit/)).toBeInTheDocument();
    await apply(user);
    expect(onApply).toHaveBeenCalledWith({ mode: 'staged' });
  });

  it('a branch against the default branch, or against another', async () => {
    const { onApply, user } = renderPicker();
    await user.click(screen.getByRole('tab', { name: 'Branch' }));
    // The checked-out branch is where it starts, against the default branch.
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Branch' })).toHaveTextContent('feat/review'));
    expect(screen.getByRole('combobox', { name: 'Compared against' })).toHaveTextContent('Default branch');
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'branch', head: 'feat/review', base: null });

    await choose(user, 'Compared against', /^develop/);
    await choose(user, 'Branch', /^main/);
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'branch', head: 'main', base: 'develop' });

    await choose(user, 'Compared against', /Default branch/);
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'branch', head: 'main', base: null });
  });

  it('one commit, picked from the history of a branch', async () => {
    const { onApply, gitReviewListCommits, user } = renderPicker();
    await user.click(screen.getByRole('tab', { name: 'Commit' }));
    await waitFor(() => expect(gitReviewListCommits).toHaveBeenCalledWith(ROOT, 'feat/review', { limit: 200 }));
    expect(screen.getByRole('button', { name: 'Compare' })).toBeDisabled();
    await choose(user, 'Commit', /Fix the parser/);
    await apply(user);
    expect(onApply).toHaveBeenCalledWith({ mode: 'commit', commit: '3f2a9c1'.padEnd(40, '0') });

    // Another branch's history gives another list, and the commit chosen is forgotten.
    await choose(user, 'Commits on', /^develop/);
    await waitFor(() => expect(gitReviewListCommits).toHaveBeenLastCalledWith(ROOT, 'develop', { limit: 200 }));
    expect(screen.getByRole('button', { name: 'Compare' })).toBeDisabled();
  });

  it('a range between two refs, from where they meet or from the first as it stands', async () => {
    const { onApply, user } = renderPicker();
    await user.click(screen.getByRole('tab', { name: 'Range' }));
    expect(screen.getByRole('button', { name: 'Compare' })).toBeDisabled();
    await choose(user, 'From', /^v1\.0/);
    await choose(user, 'To', /^develop/);
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'range', base: 'v1.0', head: 'develop', threeDot: true });

    await user.click(screen.getByRole('checkbox', { name: /From where the two meet/ }));
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'range', base: 'v1.0', head: 'develop', threeDot: false });
  });
});

describe('a branch with the work not yet committed to it', () => {
  const checkbox = () => screen.queryByRole('checkbox', { name: /Include my uncommitted changes/ });

  async function onTheBranch() {
    const rendered = renderPicker();
    await rendered.user.click(screen.getByRole('tab', { name: 'Branch' }));
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Branch' })).toHaveTextContent('feat/review'));
    return rendered;
  }

  it('is offered for the branch that is checked out, and compares the default branch with the files on disk', async () => {
    const { onApply, user } = await onTheBranch();
    expect(checkbox()).not.toBeChecked();
    await user.click(checkbox()!);
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'range', base: 'main', head: 'worktree', threeDot: true });
  });

  it('compares the branch chosen with the files on disk, when one was', async () => {
    const { onApply, user } = await onTheBranch();
    await choose(user, 'Compared against', /^develop/);
    await user.click(checkbox()!);
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'range', base: 'develop', head: 'worktree', threeDot: true });
  });

  it('is an ordinary branch review while it is not ticked', async () => {
    const { onApply, user } = await onTheBranch();
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'branch', head: 'feat/review', base: null });
  });

  it('is not offered for another branch, which has no files on disk of its own, and is not carried to it', async () => {
    const { onApply, user } = await onTheBranch();
    await user.click(checkbox()!);
    await choose(user, 'Branch', /^main/);
    expect(checkbox()).toBeNull();
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'branch', head: 'main', base: null });
  });

  it('is not offered in the other modes', async () => {
    const { user } = renderPicker();
    expect(checkbox()).toBeNull();
    await user.click(screen.getByRole('tab', { name: 'Range' }));
    expect(checkbox()).toBeNull();
  });

  it('opens ticked on a review that has it, as the branch review it is', async () => {
    renderPicker({ value: { mode: 'range', base: 'develop', head: 'worktree', threeDot: true } });
    expect(screen.getByRole('tab', { name: 'Branch', selected: true })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Compared against' })).toHaveTextContent('develop'));
    expect(checkbox()).toBeChecked();
  });
});

describe('the refs on offer', () => {
  it('say what each is and how far it is from the default branch', async () => {
    const { user } = renderPicker();
    await user.click(screen.getByRole('tab', { name: 'Branch' }));
    const trigger = screen.getByRole('combobox', { name: 'Branch' });
    await waitFor(() => expect(trigger).toBeEnabled());
    await user.click(trigger);
    expect(await screen.findByRole('option', { name: /feat\/review.*Work on feat\/review · 3 ahead, 1 behind/ })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: /origin\/main/ })).toBeInTheDocument();
    expect(screen.getByRole('option', { name: /v1\.0/ })).toBeInTheDocument();
  });

  it('are read once for every picker', async () => {
    const { gitReviewListRefs, user } = renderPicker();
    await user.click(screen.getByRole('tab', { name: 'Range' }));
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'From' })).toBeEnabled());
    expect(gitReviewListRefs).toHaveBeenCalledTimes(1);
    expect(gitReviewListRefs).toHaveBeenCalledWith(ROOT, null, 300);
  });
});

describe('starting from a comparison', () => {
  it('opens on its mode with its values', async () => {
    renderPicker({ value: { mode: 'range', base: 'v1.0', head: 'develop', threeDot: false } });
    expect(screen.getByRole('tab', { name: 'Range', selected: true })).toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'From' })).toHaveTextContent('v1.0'));
    expect(screen.getByRole('combobox', { name: 'To' })).toHaveTextContent('develop');
    expect(screen.getByRole('checkbox', { name: /From where the two meet/ })).not.toBeChecked();
  });

  it('shows a ref that is not among those listed', async () => {
    renderPicker({ value: { mode: 'branch', head: 'HEAD~2', base: null } });
    await waitFor(() => expect(screen.getByRole('combobox', { name: 'Branch' })).toHaveTextContent('HEAD~2'));
  });
});

describe('applying', () => {
  it('waits for a branch to compare when the repository has none yet', async () => {
    const { user } = renderPicker({ repository: repositoryFixture({ head: { kind: 'unborn', name: 'main' } }) });
    await user.click(screen.getByRole('tab', { name: 'Branch' }));
    expect(screen.getByRole('button', { name: 'Compare' })).toBeDisabled();
  });

  it('is busy while it works', () => {
    renderPicker({ pending: true });
    expect(screen.getByRole('button', { name: 'Working…' })).toBeDisabled();
  });

  it('shows the backend\'s refusal until something is changed', async () => {
    const { user } = renderPicker({ error: 'Pick a branch other than main' });
    expect(screen.getByRole('alert')).toHaveTextContent('Pick a branch other than main');
    await user.click(screen.getByRole('tab', { name: 'Staged' }));
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('shows the refusal again when the same comparison is tried again', async () => {
    const { user } = renderPicker({ error: 'Pick a branch other than main' });
    await user.click(screen.getByRole('checkbox', { name: /Include files git doesn't track yet/ }));
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    await apply(user);
    expect(screen.getByRole('alert')).toHaveTextContent('Pick a branch other than main');
  });
});

describe('a repository with more refs than one read returns', () => {
  const many = Array.from({ length: 400 }, (_, at) => refFixture(`ref-${String(at).padStart(3, '0')}`));
  const branchAgainst = { mode: 'branch', head: 'main', base: null } as const;

  function renderMany() {
    const onApply = vi.fn<(comparison: Comparison) => void>();
    // The repository answers what matches, and no more than it is asked for.
    const gitReviewListRefs = vi.fn((_root: string, query?: string | null, limit?: number | null) =>
      Promise.resolve(ok(many.filter((ref) => !query || ref.short.includes(query)).slice(0, limit ?? many.length))),
    );
    renderWithApi(<ComparisonPicker repository={repositoryFixture()} value={branchAgainst} submitLabel="Compare" onApply={onApply} />, {
      gitReviewListRefs,
    });
    return { onApply, gitReviewListRefs, user: userEvent.setup() };
  }

  it('asks the repository for what is typed, so a ref past the first 300 can be picked', async () => {
    const { onApply, gitReviewListRefs, user } = renderMany();
    const trigger = screen.getByRole('combobox', { name: 'Compared against' });
    await waitFor(() => expect(trigger).toBeEnabled());
    await user.click(trigger);
    // By text, not role and name, and pasted, not typed: each would go over the 300 refs again.
    expect(screen.queryByText(/^ref-350/)).not.toBeInTheDocument();
    await user.click(screen.getByRole('combobox', { name: 'Search compared against' }));
    await user.paste('ref-350');
    await user.click(await screen.findByRole('option', { name: /^ref-350/ }));
    expect(gitReviewListRefs).toHaveBeenCalledWith(ROOT, 'ref-350', 300);
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'branch', head: 'main', base: 'ref-350' });
  });

  it('offers what is typed as a revision of its own, for what git names and no list holds', async () => {
    const { onApply, user } = renderMany();
    const trigger = screen.getByRole('combobox', { name: 'Compared against' });
    await waitFor(() => expect(trigger).toBeEnabled());
    await user.click(trigger);
    await user.click(screen.getByRole('combobox', { name: 'Search compared against' }));
    await user.paste('HEAD~3');
    await user.click(await screen.findByRole('option', { name: /Use “HEAD~3”/ }));
    await apply(user);
    expect(onApply).toHaveBeenLastCalledWith({ mode: 'branch', head: 'main', base: 'HEAD~3' });
  });
});

describe('a repository with more commits than one read returns', () => {
  const manyCommits = Array.from({ length: 240 }, (_, at) =>
    commitFixture(`c${String(at).padStart(6, '0')}`, `Commit ${at}`),
  );

  it('loads older commits past the initial 200 limit when requested', async () => {
    const onApply = vi.fn<(comparison: Comparison) => void>();
    const gitReviewListRefs = vi.fn().mockResolvedValue(ok(refs));
    const gitReviewListCommits = vi.fn((_root: string, _head: string, options?: { limit?: number | null }) =>
      Promise.resolve(ok(manyCommits.slice(0, options?.limit ?? 200))),
    );
    renderWithApi(<ComparisonPicker repository={repositoryFixture()} submitLabel="Compare" onApply={onApply} />, {
      gitReviewListRefs,
      gitReviewListCommits,
    });
    const user = userEvent.setup();

    await user.click(screen.getByRole('tab', { name: 'Commit' }));
    await waitFor(() => expect(gitReviewListCommits).toHaveBeenCalledWith(ROOT, 'feat/review', { limit: 200 }));

    const loadOlder = await screen.findByRole('button', { name: 'Load older commits' });
    await user.click(loadOlder);
    await waitFor(() => expect(gitReviewListCommits).toHaveBeenLastCalledWith(ROOT, 'feat/review', { limit: 400 }));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Load older commits' })).not.toBeInTheDocument());

    await choose(user, 'Commit', /^Commit 235/);
    await apply(user);
    expect(onApply).toHaveBeenCalledWith({ mode: 'commit', commit: 'c000235'.padEnd(40, '0') });
  });
});
