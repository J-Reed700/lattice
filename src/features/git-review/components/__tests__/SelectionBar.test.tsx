import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { availableActions } from '../../model/selectionActions';
import { SelectionBar } from '../SelectionBar';

const round = { headKind: 'worktree' as const, headCommit: 'h', baseCommit: 'b' };
const picked = { path: 'src/a.rs', side: 'head' as const, startLine: 4, lineCount: 3 };

const bar = (side: 'head' | 'base' = 'head', root: string | null = '/code/x') =>
  render(
    <SelectionBar
      selection={{ ...picked, side }}
      state={availableActions({ side, status: 'modified', root, round })}
      onAction={onAction}
    />,
  );
const onAction = vi.fn();

describe('the bar on picked lines', () => {
  it('is a toolbar named for the lines, with the five actions in order', () => {
    onAction.mockReset();
    bar();
    const toolbar = screen.getByRole('toolbar', { name: 'Actions for lines 4–6' });
    expect(Array.from(toolbar.querySelectorAll('button')).map((button) => button.textContent)).toEqual([
      'Comment',
      'Suggest',
      'Ask',
      'Copy link',
      'Explore',
    ]);
  });

  it('names each action’s key in its title', () => {
    bar();
    expect(screen.getByRole('button', { name: 'Comment' })).toHaveAttribute('title', 'Comment (c)');
    expect(screen.getByRole('button', { name: 'Suggest' })).toHaveAttribute('title', 'Suggest (⇧C)');
    expect(screen.getByRole('button', { name: 'Ask' })).toHaveAttribute('title', 'Ask (t)');
    expect(screen.getByRole('button', { name: 'Copy link' })).toHaveAttribute('title', 'Copy link (y)');
    expect(screen.getByRole('button', { name: 'Explore' })).toHaveAttribute('title', 'Explore (e)');
  });

  it('reports the action that was pressed', async () => {
    onAction.mockReset();
    bar();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Ask' }));
    await user.click(screen.getByRole('button', { name: 'Comment' }));
    expect(onAction.mock.calls).toEqual([['ask'], ['comment']]);
  });

  it('disables an action that cannot apply to the old version, and says why in its title', async () => {
    onAction.mockReset();
    bar('base');
    const suggest = screen.getByRole('button', { name: 'Suggest' });
    expect(suggest).toBeDisabled();
    expect(suggest.getAttribute('title')).toMatch(/^Suggest: .*new version/);
    expect(screen.getByRole('button', { name: 'Explore' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Comment' })).toBeEnabled();
    await userEvent.setup().click(suggest);
    expect(onAction).not.toHaveBeenCalled();
  });

  it('disables asking and Explorer for a change that is not in a repository on disk', () => {
    bar('head', null);
    expect(screen.getByRole('button', { name: 'Ask' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Explore' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Copy link' })).toBeEnabled();
  });
});
