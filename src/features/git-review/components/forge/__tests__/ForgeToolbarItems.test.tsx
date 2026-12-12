import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import '@/tests/interactionDom';

import { linkedFixture, renderLinked, summaryFixture } from './forgeFixtures';
import { forgeLabels } from '../../../model/forgeLabels';
import { useForgeViewStore } from '../../../stores/forgeViewStore';
import { ForgeToolbarItems } from '../ForgeToolbarItems';

import type { LinkedReview } from '../ForgeReviewContext';

function items(over: Partial<LinkedReview> | null = {}) {
  const onRefresh = vi.fn();
  const view = renderLinked(<ForgeToolbarItems onRefresh={onRefresh} refreshing={false} />, {
    linked: over === null ? null : linkedFixture({ source: 'local', ...over }),
  });
  return { ...view, onRefresh, user: userEvent.setup() };
}

beforeEach(() => {
  useForgeViewStore.setState(useForgeViewStore.getInitialState(), true);
});

describe('what a linked review adds to the toolbar', () => {
  it('names the change request, with its reference, and says what it is on hover', () => {
    items();
    const reference = screen.getByText('!12');
    expect(reference).toHaveAttribute('title', 'Merge request !12: Add column strip');
  });

  it('uses the words of the forge it is told of', () => {
    items({ labels: forgeLabels('github'), summary: summaryFixture({ reference: '#128', title: 'Add strip' }) });
    expect(screen.getByText('#128')).toHaveAttribute('title', 'Pull request #128: Add strip');
  });

  it('shows where syncing stands, and where the code is read from', () => {
    items({ source: 'forge' });
    expect(screen.getByRole('status')).toHaveTextContent('Reading from GitLab');
  });

  it('shows or hides the Overview', async () => {
    const { user } = items();
    const toggle = screen.getByRole('button', { name: 'Overview' });
    expect(toggle).toHaveAttribute('aria-pressed', 'true');
    expect(toggle).toHaveAttribute('title', 'Show or hide the overview (o)');
    await user.click(toggle);
    expect(useForgeViewStore.getState().overview).toBe('hidden');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    await user.click(toggle);
    expect(useForgeViewStore.getState().overview).toBe('pinned');
  });

  it('counts a folded Overview as shown, so the button hides it', async () => {
    useForgeViewStore.setState({ overview: 'collapsed' });
    const { user } = items();
    expect(screen.getByRole('button', { name: 'Overview' })).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByRole('button', { name: 'Overview' }));
    expect(useForgeViewStore.getState().overview).toBe('hidden');
  });

  it('adds nothing to a review of local changes', () => {
    const { container } = items(null);
    expect(container).toBeEmptyDOMElement();
  });
});
