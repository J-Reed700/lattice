import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { fileEdit, fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { failed, ok, refFixture, repositoryFixture, reviewFixture, ROOT } from '../../__tests__/fixtures';
import { registerColumnFlush } from '../../stores/editViewStore';
import { ComparisonTrigger } from '../ComparisonTrigger';

vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

const outcome = { review: reviewFixture(), moved: 0, outdated: 0, fileGone: 0 };

function renderTrigger(api: Parameters<typeof renderWithApi>[1] = {}) {
  const gitReviewSetComparison = vi.fn().mockResolvedValue(ok(outcome));
  renderWithApi(
    <TooltipProvider delayDuration={0}>
      <ComparisonTrigger review={reviewFixture()} />
    </TooltipProvider>,
    {
      gitReviewOpenRepository: vi.fn().mockResolvedValue(ok(repositoryFixture())),
      gitReviewListRefs: vi.fn().mockResolvedValue(ok([refFixture('main')])),
      gitReviewSetComparison,
      ...api,
    },
  );
  return { gitReviewSetComparison, user: userEvent.setup() };
}

/** Opens the picker and asks to compare, with what it starts from. */
async function compare(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole('button', { name: /Change what is compared/ }));
  const button = await screen.findByRole('button', { name: 'Compare' });
  await waitFor(() => expect(button).toBeEnabled());
  await user.click(button);
}

/** A file of the review with text typed in and not saved. */
const typeInto = (path: string) => {
  fileOnDisk(ROOT, path, 'one\n');
  typedInto(ROOT, path, 'two\n');
};

beforeEach(() => resetFileEdit());

describe('comparing something else', () => {
  it('makes the new round at once when nothing is unsaved', async () => {
    const { gitReviewSetComparison, user } = renderTrigger();

    await compare(user);

    await waitFor(() => expect(gitReviewSetComparison).toHaveBeenCalledWith('r1', { mode: 'uncommitted', untracked: true }));
    expect(fileEdit.guards).toEqual([]);
  });

  it('asks about the unsaved files first, and makes the round once the person goes on', async () => {
    typeInto('src/a.rs');
    const { gitReviewSetComparison, user } = renderTrigger();

    await compare(user);

    await waitFor(() => expect(gitReviewSetComparison).toHaveBeenCalledOnce());
    expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['src/a.rs'] }]);
  });

  it('stays on the review as it is when the person chooses to stay', async () => {
    typeInto('src/a.rs');
    fileEdit.guardAnswer = false;
    const { gitReviewSetComparison, user } = renderTrigger();

    await compare(user);

    await waitFor(() => expect(fileEdit.guards).toHaveLength(1));
    expect(gitReviewSetComparison).not.toHaveBeenCalled();
  });

  it('takes what the columns have typed and not handed over before it asks', async () => {
    fileOnDisk(ROOT, 'src/a.rs', 'one\n');
    const unregister = registerColumnFlush(() => typedInto(ROOT, 'src/a.rs', 'two\n'));
    try {
      const { user } = renderTrigger();

      await compare(user);

      await waitFor(() => expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['src/a.rs'] }]));
    } finally {
      unregister();
    }
  });

  it('says why under the picker when the backend refuses', async () => {
    const { user } = renderTrigger({ gitReviewSetComparison: vi.fn().mockResolvedValue(failed('Pick a branch other than main')) });

    await compare(user);

    expect(await screen.findByText('Pick a branch other than main')).toBeInTheDocument();
  });
});
