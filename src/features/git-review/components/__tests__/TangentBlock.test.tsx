import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { tangentFixture } from '../../__tests__/codeTangentsMock';
import { TangentBlock, type TangentBlockProps } from '../TangentBlock';

vi.mock('@/features/code-tangents', async () => (await import('../../__tests__/codeTangentsMock')).codeTangentsModule());

function block(over: Partial<TangentBlockProps> = {}) {
  const props: TangentBlockProps = {
    tangent: tangentFixture('t1', { startLine: 4, lineCount: 3 }, { replies: 2 }),
    side: 'head',
    open: false,
    focus: false,
    onFocused: vi.fn(),
    onToggle: vi.fn(),
    ...over,
  };
  render(<TangentBlock {...props} />);
  return { props, user: userEvent.setup() };
}

describe('a tangent folded', () => {
  it('is one line: where it is, its title and how far the conversation has gone', () => {
    block();
    const line = screen.getByRole('article', { name: 'Tangent on lines 4–6 (head), folded' });
    expect(line).toHaveTextContent('lines 4–6 (head)');
    expect(line).toHaveTextContent('Question t1 · 2 replies');
  });

  it('shows no count of replies for a conversation that has none', () => {
    block({ tangent: tangentFixture('t1') });
    expect(screen.getByRole('article')).not.toHaveTextContent('repl');
  });

  it('opens when its arrow is pressed', async () => {
    const { props, user } = block();
    const arrow = screen.getByRole('button', { name: 'Show the tangent on lines 4–6 (head)' });
    expect(arrow).toHaveAttribute('aria-expanded', 'false');
    await user.click(arrow);
    expect(props.onToggle).toHaveBeenCalledTimes(1);
  });

  it('does not take a focus it was given while it is folded', () => {
    const { props } = block({ focus: true });
    expect(props.onFocused).not.toHaveBeenCalled();
  });
});

describe('a tangent open', () => {
  it('is the tangent’s own card, which puts it away through the same toggle', async () => {
    const { props, user } = block({ open: true });
    expect(screen.getByLabelText('Card of Question t1')).toBeInTheDocument();
    expect(screen.queryByRole('article')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Put away' }));
    expect(props.onToggle).toHaveBeenCalledTimes(1);
  });

  it('hands the card the focus it was given, and says it did, once', () => {
    const { props } = block({ open: true, focus: true });
    expect(screen.getByLabelText('Card of Question t1')).toHaveAttribute('data-autofocus', 'yes');
    expect(props.onFocused).toHaveBeenCalledTimes(1);
  });

  it('asks for no focus unless it was given one', () => {
    const { props } = block({ open: true });
    expect(screen.getByLabelText('Card of Question t1')).not.toHaveAttribute('data-autofocus');
    expect(props.onFocused).not.toHaveBeenCalled();
  });
});
