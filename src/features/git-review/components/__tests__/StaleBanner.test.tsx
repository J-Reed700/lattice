import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { reviewFixture } from '../../__tests__/fixtures';
import { StaleBanner } from '../StaleBanner';

const stale = (staleness: Partial<Wire.StalenessDto>) =>
  reviewFixture({ staleness: { stale: true, headMoved: false, filesChanged: false, newCommits: null, ...staleness } });

function banner(review: Wire.GitReviewDto, refreshing = false) {
  const onRefresh = vi.fn();
  const view = render(<StaleBanner review={review} onRefresh={onRefresh} refreshing={refreshing} />);
  return { onRefresh, user: userEvent.setup(), ...view };
}

describe('StaleBanner', () => {
  it('is nothing while the repository has not moved', () => {
    const { container } = banner(reviewFixture());
    expect(container).toBeEmptyDOMElement();
  });

  it('says the head moved and by how many commits, and offers the refresh', async () => {
    const { onRefresh, user } = banner(stale({ headMoved: true, newCommits: 2 }));
    expect(screen.getByRole('status', { name: 'This round is out of date' })).toHaveTextContent('Head moved · 2 new commits');
    expect(screen.getByText('What you are reading stays as it is until you refresh.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    expect(onRefresh).toHaveBeenCalledTimes(1);
  });

  it('says files changed when only they did, and the repository changed when it can say no more', () => {
    const { unmount } = banner(stale({ filesChanged: true }));
    expect(screen.getByRole('status')).toHaveTextContent('Files changed');
    unmount();
    banner(stale({}));
    expect(screen.getByRole('status')).toHaveTextContent('The repository has changed');
  });

  it('says what it was told to instead of the usual words about what is on screen', () => {
    const onRefresh = vi.fn();
    render(<StaleBanner review={stale({ filesChanged: true })} onRefresh={onRefresh} note="Your saved edits join the review when you leave Edit or refresh." />);
    expect(screen.getByText('Your saved edits join the review when you leave Edit or refresh.')).toBeInTheDocument();
    expect(screen.queryByText('What you are reading stays as it is until you refresh.')).toBeNull();
  });

  it('names the key that refreshes, and cannot be pressed again while it refreshes', () => {
    banner(stale({ headMoved: true }), true);
    const button = screen.getByRole('button', { name: 'Refreshing…' });
    expect(button).toBeDisabled();
    expect(button).toHaveAttribute('title', 'Read the new round (r)');
  });
});
