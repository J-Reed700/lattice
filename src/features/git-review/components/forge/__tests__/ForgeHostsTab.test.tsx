import { screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';

import { hostFixture } from './forgeFixtures';
import { ok } from '../../../__tests__/fixtures';
import { ForgeHostsTab } from '../ForgeHostsTab';

describe('the Code hosts tab of Settings', () => {
  it('is titled for what it holds and lists the hosts', async () => {
    renderWithApi(<ForgeHostsTab />, { gitReviewForgeHosts: vi.fn().mockResolvedValue(ok([hostFixture()])) });
    expect(screen.getByRole('heading', { name: 'Code hosts', level: 1 })).toBeInTheDocument();
    expect(screen.getByText('Where Lattice reads pull requests and merge requests from, and publishes your comments to when you choose.')).toBeInTheDocument();
    expect(await screen.findByText('git.example.com', { selector: 'p' })).toBeInTheDocument();
  });
});
