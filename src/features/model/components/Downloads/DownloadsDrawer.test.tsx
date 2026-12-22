import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { DOWNLOADS_QUERY_KEY } from '@/features/model/hooks/useDownloads';
import { useDownloadStore } from '@/features/model/stores/downloadStore';
import { useToastStore } from '@/stores/toastStore';
import { deferred } from '@/tests/deferred';
import type { DownloadState, DownloadStatus } from '@/types/downloads';

import { DownloadsDrawer } from './DownloadsDrawer';
import { HeaderDownloadsIndicator } from './HeaderDownloadsIndicator';

const actions = vi.hoisted(() => ({
  pauseDownload: vi.fn(),
  resumeDownload: vi.fn(),
  cancelDownload: vi.fn(),
  retryDownload: vi.fn(),
  removeDownload: vi.fn(),
  clearCompletedDownloads: vi.fn(),
}));
const api = vi.hoisted(() => ({ listDownloads: vi.fn() }));
vi.mock('@/lib/api', () => ({ default: api, VaultAPI: api }));
vi.mock('@/features/model/hooks/useDownloads', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/features/model/hooks/useDownloads')>()),
  useDownloadActions: () => actions,
}));

const row = (id: string, state: DownloadState, overrides: Partial<DownloadStatus> = {}): DownloadStatus => ({
  id, url: `https://example.org/${id}`, destination: `/models/${id}.gguf`, state, bytes_downloaded: 512, total_bytes: 1024,
  bytes_per_second: 2048, percentage: null, eta_seconds: 90, error_message: null, retry_count: 0,
  created_at: '2026-10-01T00:00:00Z', started_at: null, completed_at: null, model_name: '', model_id: null, ...overrides,
});

function renderDownloads(entries: Array<[string, DownloadStatus]>, children: ReactNode = <><DownloadsDrawer /><HeaderDownloadsIndicator /></>) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
  client.setQueryData(DOWNLOADS_QUERY_KEY, new Map(entries));
  api.listDownloads.mockResolvedValue({ ok: true, data: entries.map(([, value]) => value) });
  render(<QueryClientProvider client={client}><TooltipProvider>{children}</TooltipProvider></QueryClientProvider>);
  return client;
}

const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

beforeEach(() => {
  for (const fn of Object.values(actions)) fn.mockReset().mockResolvedValue(undefined);
  useDownloadStore.setState({ isDrawerOpen: false, listenerError: null });
  useToastStore.setState({ toasts: [] });
});

describe('HeaderDownloadsIndicator', () => {
  const entry = () => screen.queryByRole('button', { name: /^Downloads/ });

  it('shows how far the active downloads have come and opens the drawer', async () => {
    const user = userEvent.setup();
    renderDownloads([
      ['a', row('a', 'Downloading', { bytes_downloaded: 300, total_bytes: 1000 })],
      ['b', row('b', 'Pending', { bytes_downloaded: 0, total_bytes: null })],
      ['c', row('c', 'Completed')],
    ]);
    expect(entry()).toHaveAccessibleName('Downloads (2 in progress, 30%)');
    expect(screen.getByTestId('downloads-progress')).toHaveStyle({ width: '30%' });
    await user.click(entry()!);
    expect(await screen.findByRole('dialog', { name: 'Downloads' })).toBeInTheDocument();
  });

  it('counts a model once, however many files it has, and gives no percentage while no size is known', () => {
    renderDownloads([
      ['m/a', row('a', 'Paused', { model_id: 'm', total_bytes: null })],
      ['m/b', row('b', 'Pending', { model_id: 'm', total_bytes: null })],
    ]);
    expect(entry()).toHaveAccessibleName('Downloads (1 paused)');
    expect(screen.queryByTestId('downloads-progress')).not.toBeInTheDocument();
  });

  it('shows the number the drawer shows, which leaves paused downloads out', () => {
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([
      ['a', row('a', 'Downloading', { bytes_downloaded: 10, total_bytes: 100 })],
      ['b', row('b', 'Pending', { bytes_downloaded: 10, total_bytes: 100 })],
      ['c', row('c', 'Paused', { bytes_downloaded: 90, total_bytes: 100 })],
    ]);
    // The open drawer hides the rail behind it from the accessibility tree.
    expect(screen.getByRole('button', { name: /^Downloads/, hidden: true })).toHaveAccessibleName('Downloads (2 in progress, 10%)');
    expect(screen.getByRole('progressbar', { name: 'Progress of all downloads' })).toHaveAttribute('aria-valuenow', '10');
  });

  it('stays out of the rail until there is something to show', () => {
    renderDownloads([]);
    expect(entry()).not.toBeInTheDocument();
  });

  // The drawer is the only place the error is shown, and this the only way there.
  it('is there when the list could not be read, though it has no downloads', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ listenerError: 'database is locked' });
    renderDownloads([]);
    await user.click(screen.getByRole('button', { name: 'Downloads (has failures)' }));
    expect(await screen.findByText('database is locked')).toBeInTheDocument();
  });
});

describe('DownloadsDrawer', () => {
  it('says when there are no downloads and closes', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([]);
    expect(screen.getByText('No downloads')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Clear completed' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Close downloads' }));
    expect(useDownloadStore.getState().isDrawerOpen).toBe(false);
  });

  it('shows and dismisses a listener error', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true, listenerError: 'Download events stopped' });
    renderDownloads([]);
    expect(screen.getByText('Download events stopped')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Dismiss download error' }));
    expect(screen.queryByText('Download events stopped')).not.toBeInTheDocument();
  });

  it('offers the actions each state allows, keyed by the store key', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([
      ['k-run', row('run', 'Downloading', { model_name: 'Fern atlas' })],
      ['k-paused', row('paused', 'Paused')],
      ['k-failed', row('failed', 'Failed', { error_message: 'Connection reset' })],
      ['k-cancelled', row('cancelled', 'Cancelled', { bytes_downloaded: 0 })],
      ['k-done', row('done', 'Completed')],
    ]);
    const drawer = screen.getByRole('dialog', { name: 'Downloads' });
    expect(within(drawer).getByText('Fern atlas')).toBeInTheDocument();
    expect(within(drawer).getByText('1m 30s left')).toBeInTheDocument();
    expect(within(drawer).getByText('Connection reset')).toBeInTheDocument();
    expect(within(drawer).getByRole('progressbar', { name: 'Fern atlas download progress' })).toHaveAttribute('aria-valuenow', '50');
    expect(within(drawer).queryByRole('progressbar', { name: 'done.gguf download progress' })).not.toBeInTheDocument();

    expect(within(drawer).queryByRole('button', { name: 'Resume Fern atlas' })).not.toBeInTheDocument();
    await user.click(within(drawer).getByRole('button', { name: 'Pause Fern atlas' }));
    expect(actions.pauseDownload).toHaveBeenCalledWith('k-run');
    await user.click(within(drawer).getByRole('button', { name: 'Cancel Fern atlas' }));
    expect(actions.cancelDownload).toHaveBeenCalledWith('k-run');
    await user.click(within(drawer).getByRole('button', { name: 'Resume paused.gguf' }));
    expect(actions.resumeDownload).toHaveBeenCalledWith('k-paused');
    // A failed download offers only Retry (which preserves valid .part files), not a duplicate Resume button.
    expect(within(drawer).queryByRole('button', { name: 'Resume failed.gguf' })).not.toBeInTheDocument();
    await user.click(within(drawer).getByRole('button', { name: 'Retry failed.gguf' }));
    expect(actions.retryDownload).toHaveBeenCalledWith('k-failed');
    expect(within(drawer).queryByRole('button', { name: 'Resume cancelled.gguf' })).not.toBeInTheDocument();
    await user.click(within(drawer).getByRole('button', { name: 'Remove done.gguf from list' }));
    expect(actions.removeDownload).toHaveBeenCalledWith('k-done');
  });

  it('disables a row while its action runs and reports a failure', async () => {
    const user = userEvent.setup();
    const pending = deferred<void>();
    actions.pauseDownload.mockReturnValue(pending.promise);
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([['k-run', row('run', 'Downloading')]]);
    await user.click(screen.getByRole('button', { name: 'Pause run.gguf' }));
    expect(screen.getByRole('button', { name: 'Cancel run.gguf' })).toBeDisabled();
    await act(async () => { pending.reject(new Error('backend busy')); });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Cancel run.gguf' })).toBeEnabled());
    expect(toasts()).toEqual([{ title: 'Could not pause download', message: 'backend busy' }]);
  });

  it('clears completed downloads and reports a failure', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([['k-done', row('done', 'Completed')]]);
    await user.click(screen.getByRole('button', { name: 'Clear completed' }));
    expect(actions.clearCompletedDownloads).toHaveBeenCalled();
    actions.clearCompletedDownloads.mockRejectedValue(new Error('locked'));
    await user.click(screen.getByRole('button', { name: 'Clear completed' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: 'Could not clear completed downloads', message: 'locked' }]));
  });

  it('groups a multi-file model and expands to its files', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([
      ['bird/config.json', row('row-1', 'Completed', { model_id: 'bird', model_name: 'Bird calls', destination: '/models/bird/config.json', bytes_downloaded: 1024 })],
      ['bird/weights', row('row-2', 'Downloading', { model_id: 'bird', model_name: 'Bird calls', destination: '/models/bird/1_Pooling/weights.bin', bytes_per_second: 4096 })],
    ]);
    const group = screen.getByRole('button', { name: /^Bird calls/ });
    expect(group).toHaveAttribute('aria-expanded', 'false');
    expect(group).toHaveTextContent('1/2 files');
    expect(screen.getByRole('progressbar', { name: 'Bird calls download progress' })).toBeInTheDocument();
    await user.click(group);
    expect(group).toHaveAttribute('aria-expanded', 'true');
    await user.click(screen.getByRole('button', { name: 'Pause 1_Pooling/weights.bin' }));
    expect(actions.pauseDownload).toHaveBeenCalledWith('bird/weights');
    expect(screen.getByRole('button', { name: 'Remove config.json from list' })).toBeInTheDocument();
  });

  it('shows a failed group’s message and no progress for a finished group', () => {
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([
      ['m/a', row('a', 'Failed', { model_id: 'm', model_name: 'Moss', error_message: 'Disk full' })],
      ['m/b', row('b', 'Completed', { model_id: 'm', model_name: 'Moss' })],
      ['n/a', row('na', 'Completed', { model_id: 'n', model_name: 'Lichen' })],
      ['n/b', row('nb', 'Completed', { model_id: 'n', model_name: 'Lichen' })],
    ]);
    expect(screen.getByText('Disk full')).toBeInTheDocument();
    expect(screen.queryByRole('progressbar', { name: 'Lichen download progress' })).not.toBeInTheDocument();
  });

  it('puts downloads in sections by what they need, and queued ones after running ones', () => {
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([
      ['old', row('old', 'Completed', { completed_at: '2026-10-01T00:00:00Z' })],
      ['queued', row('queued', 'Pending')],
      ['paused', row('paused', 'Paused')],
      ['new', row('new', 'Completed', { completed_at: '2026-10-03T00:00:00Z' })],
      ['dropped', row('dropped', 'Cancelled', { completed_at: '2026-10-02T00:00:00Z' })],
      ['running', row('running', 'Downloading')],
      ['broken', row('broken', 'Failed', { error_message: 'Disk full' })],
    ]);
    const drawer = screen.getByRole('dialog', { name: 'Downloads' });
    const listed = within(drawer).getAllByRole('region').map((section) => [
      section.getAttribute('aria-label'),
      ...within(section).getAllByText(/\.gguf$/).map((name) => name.textContent),
    ]);
    expect(listed).toEqual([
      ['Needs attention', 'broken.gguf'],
      ['In progress', 'running.gguf', 'queued.gguf'],
      ['Paused', 'paused.gguf'],
      ['History', 'new.gguf', 'dropped.gguf', 'old.gguf'],
    ]);
  });

  it('adds up what is in progress from the second download on', () => {
    useDownloadStore.setState({ isDrawerOpen: true });
    const mb = 1024 * 1024;
    renderDownloads([
      ['a', row('a', 'Downloading', { bytes_downloaded: 40 * mb, total_bytes: 100 * mb, bytes_per_second: 6 * mb })],
      ['b', row('b', 'Downloading', { bytes_downloaded: 10 * mb, total_bytes: 100 * mb, bytes_per_second: 4 * mb })],
      ['c', row('c', 'Paused', { bytes_downloaded: 90 * mb, total_bytes: 100 * mb, bytes_per_second: 9 * mb })],
    ]);
    expect(screen.getByText('2 downloads in progress')).toBeInTheDocument();
    expect(screen.getByRole('progressbar', { name: 'Progress of all downloads' })).toHaveAttribute('aria-valuenow', '25');
    expect(screen.getByText('10 MB/s')).toBeInTheDocument();
    expect(screen.getByText('15s left')).toBeInTheDocument();
  });

  it('calls downloads that all wait queued, not in progress', () => {
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([
      ['a', row('a', 'Pending', { bytes_per_second: 0 })],
      ['b', row('b', 'Pending', { bytes_per_second: 0 })],
    ]);
    expect(screen.getByText('2 downloads queued')).toBeInTheDocument();
    expect(screen.queryByText('Waiting for data')).not.toBeInTheDocument();
  });

  it('still reaches a model’s other files when acting on one files them under new keys', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true });
    const file = (id: string) => row(id, 'Paused', { model_id: 'bird', model_name: 'Bird calls' });
    const client = renderDownloads([['a', file('a')], ['b', file('b')]]);
    actions.resumeDownload.mockImplementationOnce(async () => {
      client.setQueryData(DOWNLOADS_QUERY_KEY, new Map([['bird:a', { ...file('a'), state: 'Downloading' }], ['bird:b', file('b')]]));
    });
    await user.click(screen.getByRole('button', { name: 'Resume Bird calls' }));
    await waitFor(() => expect(actions.resumeDownload.mock.calls).toEqual([['a'], ['bird:b']]));
  });

  it('acts on all of a model’s files the action applies to, queued ones first', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true });
    const file = (id: string, state: DownloadState) => row(id, state, { model_id: 'bird', model_name: 'Bird calls' });
    const client = renderDownloads([
      ['bird/a', file('a', 'Downloading')],
      ['bird/b', file('b', 'Pending')],
      ['bird/c', file('c', 'Completed')],
      ['bird/d', file('d', 'Downloading')],
    ]);
    // Finishes while the others are being paused, so there is nothing left of it to pause.
    actions.pauseDownload.mockImplementationOnce(async () => {
      client.setQueryData<Map<string, DownloadStatus>>(DOWNLOADS_QUERY_KEY, (now) => new Map(now).set('bird/d', file('d', 'Completed')));
    });
    await user.click(screen.getByRole('button', { name: 'Pause Bird calls' }));
    await waitFor(() => expect(actions.pauseDownload.mock.calls).toEqual([['bird/b'], ['bird/a']]));
    expect(screen.queryByRole('button', { name: 'Remove Bird calls from list' })).not.toBeInTheDocument();
  });

  it('asks before cancelling a whole model', async () => {
    const user = userEvent.setup();
    useDownloadStore.setState({ isDrawerOpen: true });
    renderDownloads([
      ['bird/a', row('a', 'Downloading', { model_id: 'bird', model_name: 'Bird calls' })],
      ['bird/b', row('b', 'Paused', { model_id: 'bird', model_name: 'Bird calls' })],
    ]);
    await user.click(screen.getByRole('button', { name: 'Cancel Bird calls' }));
    expect(actions.cancelDownload).not.toHaveBeenCalled();
    await user.click(await screen.findByRole('button', { name: /^Cancel download/ }));
    await waitFor(() => expect(actions.cancelDownload.mock.calls).toEqual([['bird/b'], ['bird/a']]));
  });
});
