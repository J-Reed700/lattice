import { act, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useDownloadStore } from '@/features/model/stores/downloadStore';

import { DownloadsDrawerOnDemand } from './DownloadsDrawerOnDemand';

vi.mock('./DownloadsDrawer', () => ({ DownloadsDrawer: () => <div>drawer</div> }));

describe('DownloadsDrawerOnDemand', () => {
  beforeEach(() => useDownloadStore.setState({ isDrawerOpen: false }));

  it('mounts the drawer on its first opening and keeps it, so it can animate away', async () => {
    render(<DownloadsDrawerOnDemand />);
    expect(screen.queryByText('drawer')).not.toBeInTheDocument();

    act(() => useDownloadStore.getState().openDrawer());
    expect(await screen.findByText('drawer')).toBeInTheDocument();

    act(() => useDownloadStore.getState().closeDrawer());
    expect(screen.getByText('drawer')).toBeInTheDocument();
  });
});
