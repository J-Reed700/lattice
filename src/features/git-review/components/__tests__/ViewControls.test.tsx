import { act, fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { polyfillRadixSelect } from '@/features/settings/components/radixSelectTestUtils';

import '@/tests/interactionDom';

import { reviewFixture } from '../../__tests__/fixtures';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { ViewControls } from '../ViewControls';

const initial = useReviewViewStore.getInitialState();
const state = () => useReviewViewStore.getState();

const renderControls = () =>
  render(
    <TooltipProvider>
      <ViewControls />
    </TooltipProvider>,
  );

beforeEach(() => {
  useReviewViewStore.setState(initial, true);
  localStorage.clear();
});

describe('how the columns read', () => {
  it('switches between unified and split', async () => {
    const user = userEvent.setup();
    renderControls();
    expect(screen.getByRole('tab', { name: 'Unified', selected: true })).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: 'Split' }));
    expect(state().diffMode).toBe('split');
    await user.click(screen.getByRole('tab', { name: 'Unified' }));
    expect(state().diffMode).toBe('unified');
  });

  it('wraps lines and collapses viewed columns, each a pressed or released button', async () => {
    const user = userEvent.setup();
    renderControls();
    const wrap = screen.getByRole('button', { name: 'Wrap lines' });
    expect(wrap).toHaveAttribute('aria-pressed', 'false');
    await user.click(wrap);
    expect(state().wrap).toBe(true);
    expect(wrap).toHaveAttribute('aria-pressed', 'true');

    await user.click(screen.getByRole('button', { name: 'Collapse viewed columns' }));
    expect(state().autoCollapseViewed).toBe(true);
    await user.click(screen.getByRole('button', { name: 'Collapse viewed columns' }));
    expect(state().autoCollapseViewed).toBe(false);
  });

  it('shows what the store holds for width, whitespace and order', () => {
    renderControls();
    expect(screen.getByRole('combobox', { name: 'Column width' })).toHaveTextContent('Fixed width');
    expect(screen.getByRole('combobox', { name: 'Whitespace' })).toHaveTextContent('Ignore trailing whitespace');
    expect(screen.getByRole('combobox', { name: 'Column order' })).toHaveTextContent('Tree order');
    expect(screen.getByRole('spinbutton', { name: 'Column width in pixels' })).toHaveValue('760');
  });

  it('steps a fixed width within the allowed range', async () => {
    const user = userEvent.setup();
    renderControls();
    await user.click(screen.getByRole('button', { name: 'Wider columns' }));
    expect(state().defaultWidth).toEqual({ kind: 'px', px: 800 });
    await user.click(screen.getByRole('button', { name: 'Narrower columns' }));
    await user.click(screen.getByRole('button', { name: 'Narrower columns' }));
    expect(state().defaultWidth).toEqual({ kind: 'px', px: 720 });
  });

  it('has the pixel width only while the width is a fixed one', () => {
    renderControls();
    act(() => state().setDefaultWidth({ kind: 'fit', across: 2 }));
    expect(screen.getByRole('combobox', { name: 'Column width' })).toHaveTextContent('Fit 2 columns');
    expect(screen.queryByRole('spinbutton', { name: 'Column width in pixels' })).not.toBeInTheDocument();
  });

  it('offers Discussions first among the orders, and orders by it when it is picked', async () => {
    polyfillRadixSelect();
    renderControls();
    const trigger = screen.getByRole('combobox', { name: 'Column order' });
    act(() => trigger.focus());
    fireEvent.keyDown(trigger, { key: 'ArrowDown' });
    expect((await screen.findAllByRole('option')).map((option) => option.textContent)).toEqual([
      'Tree order',
      'Largest first',
      'Discussions first',
      'Unviewed first',
    ]);
    const option = screen.getByRole('option', { name: 'Discussions first' });
    act(() => option.focus());
    fireEvent.keyDown(option, { key: 'Enter' });
    expect(state().columnOrder).toBe('discussions');
    expect(screen.getByRole('combobox', { name: 'Column order' })).toHaveTextContent('Discussions first');
  });

  it('follows the store when something else changes it', () => {
    renderControls();
    act(() => {
      state().setColumnOrder('unviewed');
      state().setDiffOptions({ whitespace: 'ignoreAll', eol: 'normalize' });
    });
    expect(screen.getByRole('combobox', { name: 'Column order' })).toHaveTextContent('Unviewed first');
    expect(screen.getByRole('combobox', { name: 'Whitespace' })).toHaveTextContent('Ignore all whitespace');
  });

  it('syncs active layout pill with defaultViewModeFor on non-Git folders containing code files', async () => {
    const user = userEvent.setup();
    const folderReview = reviewFixture({
      id: 'r-folder-code',
      root: '/tmp/scripts',
      comparison: { mode: 'folder_baseline', root: '/tmp/scripts' },
      sourceKind: 'folder_baseline',
    });

    render(
      <TooltipProvider>
        <ViewControls review={folderReview} activePath="src/main.rs" />
      </TooltipProvider>,
    );

    // Code files in a non-Git folder render in Unified by default, so Unified is selected and Redline is clickable.
    expect(screen.getByRole('tab', { name: 'Unified', selected: true })).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: 'Redline' }));
    expect(state().reviewModes['r-folder-code']).toBe('redline');
    expect(screen.getByRole('tab', { name: 'Redline', selected: true })).toBeInTheDocument();
  });

  it('keeps Redline session-scoped to one Git review without altering global diffMode or other Git reviews', async () => {
    const user = userEvent.setup();
    const reviewA = reviewFixture({ id: 'r-git-a', sourceKind: 'git' });
    const reviewB = reviewFixture({ id: 'r-git-b', sourceKind: 'git' });

    const { rerender } = render(
      <TooltipProvider>
        <ViewControls review={reviewA} activePath="src/lib.rs" />
      </TooltipProvider>,
    );

    expect(screen.getByRole('tab', { name: 'Unified', selected: true })).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: 'Redline' }));
    expect(state().reviewModes['r-git-a']).toBe('redline');
    expect(state().diffMode).toBe('unified');
    const persisted = JSON.parse(localStorage.getItem('review.view') ?? 'null') as {
      state?: Record<string, unknown>;
    } | null;
    expect(persisted?.state?.diffMode).toBe('unified');
    expect(persisted?.state).not.toHaveProperty('reviewModes');

    // Opening another Git review stays on Unified (unaffected by reviewA's Redline choice).
    rerender(
      <TooltipProvider>
        <ViewControls review={reviewB} activePath="src/main.rs" />
      </TooltipProvider>,
    );
    expect(screen.getByRole('tab', { name: 'Unified', selected: true })).toBeInTheDocument();
    expect(state().reviewModes['r-git-b']).toBeUndefined();
  });
});
