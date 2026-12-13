import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { commitFixture, failed, ok, refFixture, repositoryFixture, reviewFixture, ROOT, summaryFixture } from '../../__tests__/fixtures';
import { ReviewStart } from '../ReviewStart';

const mocks = vi.hoisted(() => ({
  folders: [] as Array<{ root: string; name: string; exists: boolean }>,
}));
vi.mock('@/features/explorer', () => ({ useExplorerFolders: () => ({ folders: mocks.folders }) }));

const NOT_A_REPOSITORY = "This folder isn't inside a git repository.";

/** The route the app is at, so a click that navigates can be seen to. */
function Where() {
  const { pathname, search } = useLocation();
  return <p data-testid="where">{pathname + search}</p>;
}

type Api = Parameters<typeof renderWithApi>[1];

function renderStart(api: Api, root: string | null = null) {
  return renderWithApi(
    <MemoryRouter initialEntries={['/review']}>
      <ReviewStart root={root} />
      <Where />
    </MemoryRouter>,
    {
      gitReviewList: vi.fn().mockResolvedValue(ok([])),
      gitReviewListRefs: vi.fn().mockResolvedValue(ok([refFixture('feat/review'), refFixture('main')])),
      gitReviewListCommits: vi.fn().mockResolvedValue(ok([])),
      ...api,
    },
  );
}

/** Answers each path as a repository, or as the folder that is none. */
const openRepository = (repositories: Record<string, ReturnType<typeof repositoryFixture>>) =>
  vi.fn((path: string) => Promise.resolve(repositories[path] ? ok(repositories[path]) : failed(NOT_A_REPOSITORY)));

beforeEach(() => {
  mocks.folders = [];
  useToastStore.setState({ toasts: [] });
});

describe('the repositories on the start screen', () => {
  it('lists the folders Explorer knows that are repositories, and leaves the others out without a word', async () => {
    mocks.folders = [
      { root: ROOT, name: 'lattice', exists: true },
      { root: '/notes', name: 'notes', exists: true },
      { root: '/gone', name: 'gone', exists: false },
    ];
    const gitReviewOpenRepository = openRepository({ [ROOT]: repositoryFixture() });
    renderStart({ gitReviewOpenRepository });

    const rows = await screen.findAllByRole('listitem');
    expect(rows).toHaveLength(1);
    expect(within(rows[0]).getByText('lattice')).toBeInTheDocument();
    expect(within(rows[0]).getByText(/On feat\/review/)).toBeInTheDocument();
    await waitFor(() => expect(gitReviewOpenRepository).toHaveBeenCalledWith('/notes'));
    expect(gitReviewOpenRepository).not.toHaveBeenCalledWith('/gone');
    expect(screen.queryByText(NOT_A_REPOSITORY)).not.toBeInTheDocument();
    expect(screen.queryByText('notes')).not.toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('lists folders inside one repository once', async () => {
    mocks.folders = [
      { root: ROOT, name: 'lattice', exists: true },
      { root: `${ROOT}/crates`, name: 'crates', exists: true },
    ];
    const gitReviewOpenRepository = openRepository({ [ROOT]: repositoryFixture(), [`${ROOT}/crates`]: repositoryFixture() });
    renderStart({ gitReviewOpenRepository });
    await waitFor(() => expect(gitReviewOpenRepository).toHaveBeenCalledTimes(2));
    expect(await screen.findAllByRole('button', { name: 'Review uncommitted changes' })).toHaveLength(1);
  });

  it('says what the head is: a branch, a detached commit, or no commits yet', async () => {
    mocks.folders = [
      { root: '/a', name: 'a', exists: true },
      { root: '/b', name: 'b', exists: true },
      { root: '/c', name: 'c', exists: true },
    ];
    renderStart({
      gitReviewOpenRepository: openRepository({
        '/a': repositoryFixture({ root: '/a', name: 'a', head: { kind: 'branch', name: 'main', commit: 'a'.repeat(40) } }),
        '/b': repositoryFixture({ root: '/b', name: 'b', head: { kind: 'detached', commit: 'abcdef1234567890'.padEnd(40, '0') } }),
        '/c': repositoryFixture({ root: '/c', name: 'c', head: { kind: 'unborn', name: 'main' } }),
      }),
    });
    expect(await screen.findByText(/On main/)).toBeInTheDocument();
    expect(screen.getByText(/Detached at abcdef1/)).toBeInTheDocument();
    expect(screen.getByText(/No commits yet/)).toBeInTheDocument();
    // An unborn branch has nothing to compare, so it can't be reviewed as a branch.
    const unborn = screen.getByText('c').closest('li') as HTMLElement;
    expect(within(unborn).getByRole('button', { name: 'Review this branch' })).toBeDisabled();
  });

  it('shows the domain-agnostic launcher without Git repository boilerplate when no repositories are present', async () => {
    renderStart({ gitReviewOpenRepository: openRepository({}) });
    expect(await screen.findByRole('button', { name: /Document or Draft/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /^Folder\b/ })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Choose a repository…/ })).toBeInTheDocument();
    expect(screen.queryByRole('region', { name: 'Repositories' })).not.toBeInTheDocument();
  });

  it('opens the document and folder review dialogs and links to Compare', async () => {
    const user = userEvent.setup();
    renderStart({
      gitReviewOpenRepository: openRepository({}),
      gitReviewLenses: vi.fn().mockResolvedValue(ok([])),
    });

    await user.click(await screen.findByRole('button', { name: /Document or Draft/ }));
    expect(await screen.findByRole('dialog')).toHaveTextContent('Review a document or draft');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));

    await user.click(screen.getByRole('button', { name: /^Folder\b/ }));
    expect(await screen.findByRole('dialog')).toHaveTextContent('Review a folder');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));

    await user.click(screen.getByRole('button', { name: 'Compare documents in a table' }));
    expect(screen.getByTestId('where')).toHaveTextContent('/compare');
  });
});

describe('starting a review in one click', () => {
  beforeEach(() => {
    mocks.folders = [{ root: ROOT, name: 'lattice', exists: true }];
  });

  it('reviews uncommitted changes, then opens the review', async () => {
    const user = userEvent.setup();
    const gitReviewCreate = vi.fn().mockResolvedValue(ok(reviewFixture({ id: 'r7' })));
    renderStart({ gitReviewOpenRepository: openRepository({ [ROOT]: repositoryFixture() }), gitReviewCreate });
    await user.click(await screen.findByRole('button', { name: 'Review uncommitted changes' }));
    expect(gitReviewCreate).toHaveBeenCalledWith(ROOT, { mode: 'uncommitted', untracked: true }, undefined);
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r7'));
  });

  it('reviews the checked-out branch against the default branch', async () => {
    const user = userEvent.setup();
    const gitReviewCreate = vi.fn().mockResolvedValue(ok(reviewFixture({ id: 'r8' })));
    renderStart({ gitReviewOpenRepository: openRepository({ [ROOT]: repositoryFixture() }), gitReviewCreate });
    await user.click(await screen.findByRole('button', { name: 'Review this branch' }));
    expect(gitReviewCreate).toHaveBeenCalledWith(ROOT, { mode: 'branch', head: 'feat/review', base: null }, undefined);
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r8'));
  });

  it('shows the backend\'s refusal under the repository and opens nothing', async () => {
    const user = userEvent.setup();
    const gitReviewCreate = vi.fn().mockResolvedValue(failed('Pick a branch other than main'));
    renderStart({
      gitReviewOpenRepository: openRepository({ [ROOT]: repositoryFixture({ head: { kind: 'branch', name: 'main', commit: 'a'.repeat(40) } }) }),
      gitReviewCreate,
    });
    await user.click(await screen.findByRole('button', { name: 'Review this branch' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Pick a branch other than main');
    expect(screen.getByTestId('where')).toHaveTextContent(/^\/review$/);
  });

  it('opens the comparison picker for anything else', async () => {
    const user = userEvent.setup();
    const gitReviewCreate = vi.fn().mockResolvedValue(ok(reviewFixture({ id: 'r9' })));
    renderStart({ gitReviewOpenRepository: openRepository({ [ROOT]: repositoryFixture() }), gitReviewCreate });
    await user.click(await screen.findByRole('button', { name: 'Compare something else in lattice' }));
    await user.click(screen.getByRole('tab', { name: 'Staged' }));
    await user.click(screen.getByRole('button', { name: 'Start review' }));
    expect(gitReviewCreate).toHaveBeenCalledWith(ROOT, { mode: 'staged' }, undefined);
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r9'));
  });
});

describe('a repository asked for by path', () => {
  it('comes first, with its comparison picker open', async () => {
    mocks.folders = [{ root: '/other', name: 'other', exists: true }];
    renderStart(
      {
        gitReviewOpenRepository: openRepository({
          [ROOT]: repositoryFixture(),
          '/other': repositoryFixture({ root: '/other', name: 'other' }),
        }),
      },
      ROOT,
    );
    const rows = await screen.findAllByRole('listitem');
    expect(within(rows[0]).getByText('lattice')).toBeInTheDocument();
    expect(within(rows[0]).getByRole('tab', { name: 'Uncommitted' })).toBeInTheDocument();
    expect(within(rows[1]).queryByRole('tab', { name: 'Uncommitted' })).not.toBeInTheDocument();
  });

  it('is found from a folder inside it', async () => {
    renderStart({ gitReviewOpenRepository: openRepository({ [`${ROOT}/src`]: repositoryFixture() }) }, `${ROOT}/src`);
    const row = (await screen.findAllByRole('listitem'))[0];
    expect(within(row).getByRole('tab', { name: 'Uncommitted' })).toBeInTheDocument();
  });

  it('says so when it is not a repository', async () => {
    renderStart({ gitReviewOpenRepository: openRepository({}) }, '/notes/ideas');
    expect(await screen.findByRole('alert')).toHaveTextContent(`ideas: ${NOT_A_REPOSITORY}`);
  });
});

describe('reviews already made', () => {
  it('lists them with their state and size, and opens one', async () => {
    const user = userEvent.setup();
    renderStart({
      gitReviewOpenRepository: openRepository({}),
      gitReviewList: vi.fn().mockResolvedValue(
        ok([
          summaryFixture({ id: 'r1', title: 'Agent run 3', added: 412, removed: 97, filesChanged: 23, state: 'open' }),
          summaryFixture({ id: 'r2', title: 'Last week', state: 'done', filesChanged: 1, added: 1, removed: 0 }),
        ]),
      ),
    });
    const first = await screen.findByRole('button', { name: /Agent run 3/ });
    expect(first).toHaveTextContent('+412 −97 · 23 files');
    expect(first).toHaveTextContent('Open');
    expect(screen.getByRole('button', { name: /Last week/ })).toHaveTextContent('Done');
    expect(screen.getByRole('button', { name: /Last week/ })).toHaveTextContent('1 file');
    await user.click(first);
    expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r1');
  });

  it('says when the line counts are still being worked out', async () => {
    renderStart({
      gitReviewOpenRepository: openRepository({}),
      gitReviewList: vi.fn().mockResolvedValue(ok([summaryFixture({ title: 'Big', added: 5, removed: 1, statsComplete: false })])),
    });
    expect(await screen.findByRole('button', { name: /Big/ })).toHaveTextContent('+5 −1 so far');
  });

  it('shows ten at first and the rest on request', async () => {
    const user = userEvent.setup();
    const many = Array.from({ length: 14 }, (_, at) => summaryFixture({ id: `r${at}`, title: `Review ${at}` }));
    renderStart({ gitReviewOpenRepository: openRepository({}), gitReviewList: vi.fn().mockResolvedValue(ok(many)) });
    expect(await screen.findAllByRole('button', { name: /^Review \d+/ })).toHaveLength(10);
    await user.click(screen.getByRole('button', { name: 'Show all 14 reviews' }));
    expect(screen.getAllByRole('button', { name: /^Review \d+/ })).toHaveLength(14);
  });

  it('shows source-kind pills and non-auto lens badges for recent reviews', async () => {
    renderStart({
      gitReviewOpenRepository: openRepository({}),
      gitReviewList: vi.fn().mockResolvedValue(
        ok([
          summaryFixture({
            id: 'r-doc',
            root: null,
            title: 'Board Memo',
            comparison: { mode: 'document', head: { kind: 'file', path: '/docs/memo.md' } },
            lens: { kind: 'editorial', name: null, rubric: null },
            filesChanged: 1,
          }),
          summaryFixture({
            id: 'r-red',
            root: null,
            title: 'MSA Redline',
            comparison: {
              mode: 'document_comparison',
              base: { kind: 'file', path: '/docs/v1.docx' },
              head: { kind: 'file', path: '/docs/v2.docx' },
            },
            lens: { kind: 'contract', name: null, rubric: null },
            filesChanged: 1,
            added: 12,
            removed: 8,
          }),
        ]),
      ),
    });

    const docButton = await screen.findByRole('button', { name: /Board Memo/ });
    expect(docButton).toHaveTextContent('Document');
    expect(docButton).toHaveTextContent('Editorial');

    const redlineButton = screen.getByRole('button', { name: /MSA Redline/ });
    expect(redlineButton).toHaveTextContent('Redline');
    expect(redlineButton).toHaveTextContent('Contract');
    expect(redlineButton).toHaveTextContent('v1.docx → v2.docx');
  });

  it('says why the list is missing when it cannot be read', async () => {
    renderStart({ gitReviewOpenRepository: openRepository({}), gitReviewList: vi.fn().mockResolvedValue(failed('The database is locked.')) });
    expect(await screen.findByRole('alert')).toHaveTextContent('Your reviews couldn\'t be listed: The database is locked.');
  });
});

describe('Choose a repository…', () => {
  it('opens the repository that contains the folder picked', async () => {
    const user = userEvent.setup();
    const selectFolder = vi.fn().mockResolvedValue(`${ROOT}/src`);
    const gitReviewOpenRepository = openRepository({ [`${ROOT}/src`]: repositoryFixture() });
    renderStart({ selectFolder, gitReviewOpenRepository });
    await user.click(screen.getByRole('button', { name: /Choose a repository…/ }));
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent(`/review?root=${encodeURIComponent(ROOT)}`));
  });

  it('does nothing when the picker is dismissed', async () => {
    const user = userEvent.setup();
    const gitReviewOpenRepository = openRepository({});
    renderStart({ selectFolder: vi.fn().mockResolvedValue(null), gitReviewOpenRepository });
    await user.click(screen.getByRole('button', { name: /Choose a repository…/ }));
    await waitFor(() => expect(screen.getByRole('button', { name: /Choose a repository…/ })).toBeEnabled());
    expect(gitReviewOpenRepository).not.toHaveBeenCalled();
    expect(screen.getByTestId('where')).toHaveTextContent(/^\/review$/);
  });

  it('says so when the folder is inside no repository, and stays where it is', async () => {
    const user = userEvent.setup();
    renderStart({ selectFolder: vi.fn().mockResolvedValue('/notes'), gitReviewOpenRepository: openRepository({}) });
    await user.click(screen.getByRole('button', { name: /Choose a repository…/ }));
    await waitFor(() =>
      expect(useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }))).toEqual([
        { title: "Couldn't open that folder", message: NOT_A_REPOSITORY },
      ]),
    );
    expect(screen.getByTestId('where')).toHaveTextContent(/^\/review$/);
  });
});

describe('the comparison picker on the start screen', () => {
  it('offers the commits of the checked-out branch', async () => {
    const user = userEvent.setup();
    mocks.folders = [{ root: ROOT, name: 'lattice', exists: true }];
    const gitReviewListCommits = vi.fn().mockResolvedValue(ok([commitFixture('3f2a9c1', 'Fix the parser')]));
    renderStart({ gitReviewOpenRepository: openRepository({ [ROOT]: repositoryFixture() }), gitReviewListCommits });
    await user.click(await screen.findByRole('button', { name: 'Compare something else in lattice' }));
    await user.click(screen.getByRole('tab', { name: 'Commit' }));
    await waitFor(() => expect(gitReviewListCommits).toHaveBeenCalledWith(ROOT, 'feat/review', { limit: 200 }));
  });
});
