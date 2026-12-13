import { act, fireEvent, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import '@/tests/interactionDom';

import { linkedFixture, renderLinked, syncFixture } from './forgeFixtures';
import { forgeLabels } from '../../../model/forgeLabels';
import { SyncStatus } from '../SyncStatus';

import type { ForgeSync } from '../../../api/forge';
import type { LinkedReview } from '../ForgeReviewContext';

const NOW = new Date('2026-12-11T14:00:00').getTime();

function status(
  over: Partial<LinkedReview> & { sync?: ForgeSync } = {},
  props: { onRefresh?: () => void; refreshing?: boolean } = {},
) {
  const { sync, ...linkedOver } = over;
  const onRefresh = props.onRefresh ?? vi.fn();
  const view = renderLinked(<SyncStatus onRefresh={onRefresh} refreshing={props.refreshing} />, {
    linked: linkedFixture(linkedOver),
    sync,
  });
  return { ...view, onRefresh };
}

beforeEach(() => {
  vi.useFakeTimers({ toFake: ['Date', 'setInterval', 'clearInterval', 'setTimeout', 'clearTimeout'] });
  vi.setSystemTime(NOW);
});

afterEach(() => {
  vi.useRealTimers();
});

describe('where syncing stands', () => {
  it('says nothing before the first sync', () => {
    status({ source: 'local' });
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
  });

  it('says it is syncing', () => {
    status({ source: 'local', sync: syncFixture({ status: { state: 'syncing' } }) });
    expect(screen.getByRole('status')).toHaveTextContent('Syncing…');
  });

  it('says how long ago it synced, and what that found when asked', () => {
    const outcome = { changed: true, newThreads: 2, updatedThreads: 0, removedThreads: 0, headMoved: false };
    status({ source: 'local', sync: syncFixture({ status: { state: 'synced', at: NOW - 20_000, outcome } }) });
    expect(screen.getByText('Synced just now')).toHaveAttribute('title', '2 new threads');
  });

  it('counts the minutes, and says nothing new when the sync found nothing', () => {
    const outcome = { changed: false, newThreads: 0, updatedThreads: 0, removedThreads: 0, headMoved: false };
    status({ source: 'local', sync: syncFixture({ status: { state: 'synced', at: NOW - 3 * 60_000, outcome } }) });
    expect(screen.getByText('Synced 3m ago')).toHaveAttribute('title', 'Nothing new');
  });

  it('keeps counting while the page is open', () => {
    const outcome = { changed: false, newThreads: 0, updatedThreads: 0, removedThreads: 0, headMoved: false };
    status({ source: 'local', sync: syncFixture({ status: { state: 'synced', at: NOW, outcome } }) });
    expect(screen.getByText('Synced just now')).toBeInTheDocument();
    // The clock ticks every 15 seconds, so a later read has moved on.
    act(() => {
      vi.advanceTimersByTime(2 * 60_000);
    });
    expect(screen.getByText('Synced 2m ago')).toBeInTheDocument();
  });

  it('says when the host slowed it down, and when it will try again', () => {
    const retryAt = new Date('2026-12-11T14:02:00').getTime();
    status({
      source: 'local',
      sync: syncFixture({ status: { state: 'failed', at: NOW, message: 'Too many requests', rateLimited: true, retryAt } }),
    });
    const clock = new Date(retryAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
    expect(screen.getByText(`Rate limited · retrying at ${clock}`)).toHaveAttribute('title', 'Too many requests');
  });

  it('says when it could not sync for another reason, with the reason on hover', () => {
    status({
      source: 'local',
      sync: syncFixture({ status: { state: 'failed', at: NOW, message: 'Offline', rateLimited: false, retryAt: NOW + 60_000 } }),
    });
    expect(screen.getByText(/Couldn't sync · retrying at/)).toHaveAttribute('title', 'Offline');
  });
});

describe('where the code is read from', () => {
  it('says so when it is read through the host, in the host’s own name', () => {
    status({ source: 'forge', labels: forgeLabels('gitlab') });
    expect(screen.getByRole('status')).toHaveTextContent('Reading from GitLab');
  });

  it('says nothing of it when the code is read from the folder', () => {
    status({ source: 'local' });
    expect(screen.getByRole('status')).not.toHaveTextContent('Reading from');
  });
});

describe('new commits', () => {
  it('offers a refresh when the change request has moved on from the round on screen', () => {
    const { onRefresh } = status({ source: 'local', sync: syncFixture({ headMoved: true }) });
    fireEvent.click(screen.getByRole('button', { name: 'New commits · Refresh' }));
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it('is not offered while a refresh is running, nor when nothing moved', () => {
    const { unmount } = status({ source: 'local', sync: syncFixture({ headMoved: true }) }, { refreshing: true });
    expect(screen.getByRole('button', { name: 'New commits · Refresh' })).toBeDisabled();
    unmount();
    status({ source: 'local', sync: syncFixture({ headMoved: false }) });
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });
});

describe('outside a linked review', () => {
  it('is not there', () => {
    renderLinked(<SyncStatus onRefresh={vi.fn()} />, { linked: null });
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });
});
