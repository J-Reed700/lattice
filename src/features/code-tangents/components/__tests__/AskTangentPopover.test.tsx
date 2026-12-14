import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { AskTangentPopover } from '../AskTangentPopover';

const h = vi.hoisted(() => ({ ask: vi.fn(), asking: false }));
vi.mock('../../api/queries', () => ({ useAskCodeTangent: () => ({ ask: h.ask, asking: h.asking }) }));

const anchor = {
  root: '/work/app',
  path: 'src/app.rs',
  startLine: 40,
  lineCount: 3,
  revision: null,
  excerpt: 'fn main() {\n    run();\n}\n',
  surface: 'explorer' as const,
};
const made = { id: 't1' };

function show() {
  const onAsked = vi.fn();
  const onCancel = vi.fn();
  render(<AskTangentPopover anchor={anchor} onAsked={onAsked} onCancel={onCancel} />);
  return { onAsked, onCancel, field: screen.getByRole('textbox', { name: 'Your question' }) };
}

beforeEach(() => {
  vi.clearAllMocks();
  h.asking = false;
  h.ask.mockResolvedValue(made);
});

describe('AskTangentPopover', () => {
  it('is named for the lines, and the cursor is already in the question', () => {
    const { field } = show();

    expect(screen.getByRole('dialog', { name: 'Ask about lines 40–42 of src/app.rs' })).toBeInTheDocument();
    expect(field).toHaveFocus();
  });

  it('asks on Enter and hands over the tangent it made', async () => {
    const user = userEvent.setup();
    const { onAsked, field } = show();

    await user.type(field, 'Why is this here?{Enter}');

    expect(h.ask).toHaveBeenCalledExactlyOnceWith(anchor, 'Why is this here?');
    expect(onAsked).toHaveBeenCalledExactlyOnceWith(made);
  });

  it('asks from the button too', async () => {
    const user = userEvent.setup();
    const { onAsked, field } = show();

    await user.type(field, 'What does it return?');
    await user.click(screen.getByRole('button', { name: 'Ask' }));

    expect(h.ask).toHaveBeenCalledExactlyOnceWith(anchor, 'What does it return?');
    expect(onAsked).toHaveBeenCalledOnce();
  });

  it('makes a new line on Shift+Enter instead of asking', async () => {
    const user = userEvent.setup();
    const { field } = show();

    await user.type(field, 'first{Shift>}{Enter}{/Shift}second');

    expect(h.ask).not.toHaveBeenCalled();
    expect(field).toHaveValue('first\nsecond');
  });

  it('asks nothing of an empty question', async () => {
    const user = userEvent.setup();
    const { field } = show();

    expect(screen.getByRole('button', { name: 'Ask' })).toBeDisabled();
    await user.type(field, '   {Enter}');

    expect(h.ask).not.toHaveBeenCalled();
  });

  it('puts itself away on Escape and on Cancel, asking nothing', async () => {
    const user = userEvent.setup();
    const { onCancel, field } = show();
    await user.type(field, 'half a thought');

    await user.keyboard('{Escape}');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));

    expect(onCancel).toHaveBeenCalledTimes(2);
    expect(h.ask).not.toHaveBeenCalled();
  });

  it('keeps the question and says why when it could not be asked', async () => {
    const user = userEvent.setup();
    h.ask.mockRejectedValue(new Error('Open the chat beside this folder once, then ask again.'));
    const { onAsked, field } = show();

    await user.type(field, 'Why?{Enter}');

    expect(await screen.findByRole('alert')).toHaveTextContent('Open the chat beside this folder once, then ask again.');
    expect(field).toHaveValue('Why?');
    expect(onAsked).not.toHaveBeenCalled();
  });

  it('shows that it is asking, and cannot be asked twice meanwhile', async () => {
    h.asking = true;
    const user = userEvent.setup();
    render(<AskTangentPopover anchor={anchor} onAsked={vi.fn()} onCancel={vi.fn()} />);

    expect(screen.getByRole('button', { name: 'Asking…' })).toBeDisabled();
    expect(screen.getByRole('textbox', { name: 'Your question' })).toBeDisabled();
    await user.click(screen.getByRole('button', { name: 'Asking…' }));
    expect(h.ask).not.toHaveBeenCalled();
  });

  it('stays while it is asking: Cancel and Escape wait for the answer', () => {
    h.asking = true;
    const onCancel = vi.fn();
    render(<AskTangentPopover anchor={anchor} onAsked={vi.fn()} onCancel={onCancel} />);

    expect(screen.getByRole('button', { name: 'Cancel' })).toBeDisabled();
    fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });

    expect(onCancel).not.toHaveBeenCalled();
  });

  it('allows tangents across more than 500 lines, and refuses blank lines', async () => {
    const user = userEvent.setup();
    const largeAnchor = { ...anchor, lineCount: 600, excerpt: 'fn line() {}\n'.repeat(600) };
    const { unmount } = render(<AskTangentPopover anchor={largeAnchor} onAsked={vi.fn()} onCancel={vi.fn()} />);

    await user.type(screen.getByRole('textbox', { name: 'Your question' }), 'Why?{Enter}');
    expect(h.ask).toHaveBeenCalledExactlyOnceWith(largeAnchor, 'Why?');
    unmount();

    h.ask.mockClear();
    render(<AskTangentPopover anchor={{ ...anchor, excerpt: '   \n' }} onAsked={vi.fn()} onCancel={vi.fn()} />);

    await user.type(screen.getByRole('textbox', { name: 'Your question' }), 'Why?{Enter}');

    expect(screen.getByRole('alert')).toHaveTextContent('The selected lines are blank.');
    expect(screen.getByRole('button', { name: 'Ask' })).toBeDisabled();
    expect(h.ask).not.toHaveBeenCalled();
  });

  it('keeps its question with the owner when the owner keeps it, and shows the one it was given', async () => {
    const user = userEvent.setup();
    const onDraftChange = vi.fn();
    render(<AskTangentPopover anchor={anchor} onAsked={vi.fn()} onCancel={vi.fn()} draft="Why is" onDraftChange={onDraftChange} />);

    expect(screen.getByRole('textbox', { name: 'Your question' })).toHaveValue('Why is');
    await user.type(screen.getByRole('textbox', { name: 'Your question' }), '?');

    expect(onDraftChange).toHaveBeenLastCalledWith('Why is?');
  });
});
