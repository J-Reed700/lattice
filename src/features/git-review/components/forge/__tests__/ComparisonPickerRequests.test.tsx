import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { hostFixture, projectFixture } from './forgeFixtures';
import { ok, refFixture, repositoryFixture } from '../../../__tests__/fixtures';
import { ComparisonPicker } from '../../ComparisonPicker';

type Api = Parameters<typeof renderWithApi>[1];

function picker(api: Api = {}) {
  const onApply = vi.fn();
  const backend = {
    gitReviewListRefs: vi.fn().mockResolvedValue(ok([refFixture('main')])),
    gitReviewListChangeRequests: vi.fn().mockResolvedValue(ok([])),
    ...api,
  };
  renderWithApi(
    <MemoryRouter>
      <ComparisonPicker repository={repositoryFixture()} submitLabel="Compare" onApply={onApply} />
    </MemoryRouter>,
    backend,
  );
  return { onApply, user: userEvent.setup() };
}

const requestTab = () => screen.queryByRole('tab', { name: 'Change request' });

describe('the tab that opens a change request from its host', () => {
  it('is there when a remote of the repository is on a host that is connected', async () => {
    picker({
      gitReviewForgeProjects: vi.fn().mockResolvedValue(ok([projectFixture()])),
      gitReviewForgeHosts: vi.fn().mockResolvedValue(ok([hostFixture()])),
    });
    expect(await screen.findByRole('tab', { name: 'Change request' })).toBeInTheDocument();
  });

  it('is there while no host is connected at all, so the way in can be found', async () => {
    picker({
      gitReviewForgeProjects: vi.fn().mockResolvedValue(ok([])),
      gitReviewForgeHosts: vi.fn().mockResolvedValue(ok([])),
    });
    expect(await screen.findByRole('tab', { name: 'Change request' })).toBeInTheDocument();
  });

  it('is there for the hosts the backend always lists when none has a token, which is how a new person sees them', async () => {
    picker({
      gitReviewForgeProjects: vi.fn().mockResolvedValue(ok([])),
      gitReviewForgeHosts: vi.fn().mockResolvedValue(
        ok([
          hostFixture({ host: 'github.com', kind: 'github', hasToken: false, username: null, verifiedAt: null }),
          hostFixture({ host: 'gitlab.com', hasToken: false, username: null, verifiedAt: null }),
        ]),
      ),
    });
    expect(await screen.findByRole('tab', { name: 'Change request' })).toBeInTheDocument();
  });

  it('is not there for a repository none of whose remotes is on a connected host', async () => {
    const gitReviewForgeHosts = vi.fn().mockResolvedValue(ok([hostFixture()]));
    picker({ gitReviewForgeProjects: vi.fn().mockResolvedValue(ok([])), gitReviewForgeHosts });
    await vi.waitFor(() => expect(gitReviewForgeHosts).toHaveBeenCalled());
    await screen.findByRole('tab', { name: 'Uncommitted' });
    expect(requestTab()).not.toBeInTheDocument();
  });

  it('is not there when the backend could not say, and the other tabs work as they did', async () => {
    const { onApply, user } = picker();
    await user.click(screen.getByRole('tab', { name: 'Staged' }));
    expect(requestTab()).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Compare' }));
    expect(onApply).toHaveBeenCalledWith({ mode: 'staged' });
  });

  it('shows the way to open one in place of the Compare button, and leaves it when another tab is picked', async () => {
    const { onApply, user } = picker({
      gitReviewForgeProjects: vi.fn().mockResolvedValue(ok([projectFixture()])),
      gitReviewForgeHosts: vi.fn().mockResolvedValue(ok([hostFixture()])),
    });
    await user.click(await screen.findByRole('tab', { name: 'Change request' }));
    expect(screen.getByRole('textbox', { name: 'Link or number' })).toBeInTheDocument();
    expect(screen.getByRole('tab', { name: 'Change request', selected: true })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Compare' })).not.toBeInTheDocument();
    expect(screen.queryByRole('checkbox', { name: /Include files git doesn't track yet/ })).not.toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: 'Branch' }));
    expect(screen.queryByRole('textbox', { name: 'Link or number' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Compare' })).toBeInTheDocument();
    expect(onApply).not.toHaveBeenCalled();
  });
});
