import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { renderWithApi } from '@/tests/renderWithApi';

import { anchorFixture, discussionFixture } from '../../__tests__/discussionFixtures';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { OutdatedBand, type OutdatedBandProps } from '../OutdatedBand';

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div>{content}</div>,
}));

const initial = useDiscussionViewStore.getInitialState();

const outdated = (id: string, over = {}) =>
  discussionFixture({
    id,
    anchorStatus: 'outdated',
    anchor: anchorFixture({ startLine: 10, lineCount: 1 }),
    quoted: [`the old text of ${id}`],
    ...over,
  });

function band(over: Partial<OutdatedBandProps> = {}) {
  const props: OutdatedBandProps = {
    reviewId: 'r1',
    discussions: [outdated('d1'), outdated('d2', { state: 'resolved' })],
    open: false,
    onToggle: vi.fn(),
    ...over,
  };
  const user = userEvent.setup();
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <OutdatedBand {...props} />
    </TooltipProvider>,
  );
  return { props, user, ...view };
}

beforeEach(() => {
  useDiscussionViewStore.setState(initial, true);
});

describe('OutdatedBand', () => {
  it('is nothing for a column without outdated discussions', () => {
    const { container } = band({ discussions: [] });
    expect(container).toBeEmptyDOMElement();
  });

  it('is folded to "Outdated (n)", with the discussions out of sight', () => {
    band();
    const toggle = screen.getByRole('button', { name: 'Outdated (2)' });
    expect(toggle).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByRole('article')).toBeNull();
  });

  it('asks to open when pressed', async () => {
    const { props, user } = band();
    await user.click(screen.getByRole('button', { name: 'Outdated (2)' }));
    expect(props.onToggle).toHaveBeenCalledTimes(1);
  });

  it('opened, lists each with the lines it was written on quoted; a resolved one is a line', () => {
    band({ open: true });
    expect(screen.getByRole('button', { name: 'Outdated (2)' })).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getAllByRole('article')).toHaveLength(2);
    expect(screen.getByLabelText('The lines it was written on')).toHaveTextContent('the old text of d1');
    // The resolved one shows its summary only, until it is unfolded.
    expect(screen.getByRole('button', { name: /^Show the discussion on/ })).toBeInTheDocument();
    expect(screen.queryByText('the old text of d2')).toBeNull();
  });

  it('remembers what the reader unfolds, and which one they are in', async () => {
    const { user } = band({ open: true });
    await user.click(screen.getByRole('button', { name: /^Show the discussion on/ }));
    expect(useDiscussionViewStore.getState().folds).toEqual({ d2: true });
    await user.click(screen.getAllByRole('article')[0]!);
    expect(useDiscussionViewStore.getState().focusedDiscussion).toBe('d1');
  });
});
