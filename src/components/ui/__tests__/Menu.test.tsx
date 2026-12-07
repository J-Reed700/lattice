import { useState } from 'react';

import { act, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { Dialog, DialogContent, DialogTitle } from '../dialog';
import { Menu, MenuItem, MenuSeparator } from '../Menu';

function RowMenu({ onSelect }: { onSelect: (action: string) => void }) {
  return (
    <Menu label="Row actions" trigger={<button type="button">Actions</button>}>
      <MenuItem onSelect={() => onSelect('rename')}>Rename</MenuItem>
      <MenuItem disabled onSelect={() => onSelect('lock')}>Lock</MenuItem>
      <MenuSeparator />
      <MenuItem onSelect={() => onSelect('delete')}>Delete</MenuItem>
    </Menu>
  );
}

/** A menu whose action reveals a field that takes focus as it appears. */
function HintMenu() {
  const [searching, setSearching] = useState(false);
  return (
    <>
      <Menu label="Claim actions" trigger={<button type="button">More</button>}>
        <MenuItem onSelect={() => setSearching(true)}>Search with a hint</MenuItem>
      </Menu>
      {searching && <input aria-label="Hint" autoFocus />}
    </>
  );
}

/** A menu whose action opens a dialog. */
function RenameMenu() {
  const [renaming, setRenaming] = useState(false);
  return (
    <>
      <Menu label="Row actions" trigger={<button type="button">Actions</button>}>
        <MenuItem onSelect={() => setRenaming(true)}>Rename</MenuItem>
      </Menu>
      <Dialog open={renaming} onOpenChange={setRenaming}>
        <DialogContent aria-describedby={undefined}>
          <DialogTitle>Rename row</DialogTitle>
        </DialogContent>
      </Dialog>
    </>
  );
}

/** Lets a deferred focus change, such as a popover's return of focus after it unmounts, run. */
async function nextTask() {
  await act(() => new Promise((resolve) => setTimeout(resolve, 0)));
}

async function open(onSelect = vi.fn()) {
  const user = userEvent.setup();
  render(<RowMenu onSelect={onSelect} />);
  const trigger = screen.getByRole('button', { name: 'Actions' });
  await user.click(trigger);
  return { user, trigger, onSelect };
}

describe('Menu', () => {
  it('opens a named menu from its button and focuses the first enabled item', async () => {
    const { trigger } = await open();
    const menu = screen.getByRole('menu', { name: 'Row actions' });
    expect(trigger).toHaveAttribute('aria-haspopup', 'menu');
    expect(trigger).toHaveAttribute('aria-expanded', 'true');
    expect(within(menu).getAllByRole('menuitem').map((item) => item.textContent)).toEqual(['Rename', 'Lock', 'Delete']);
    expect(within(menu).getByRole('menuitem', { name: 'Rename' })).toHaveFocus();
  });

  it('moves focus with the arrow keys, Home and End, wrapping and skipping disabled items', async () => {
    const { user } = await open();
    const rename = screen.getByRole('menuitem', { name: 'Rename' });
    const remove = screen.getByRole('menuitem', { name: 'Delete' });

    await user.keyboard('{ArrowDown}');
    expect(remove).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(rename).toHaveFocus();
    await user.keyboard('{ArrowUp}');
    expect(remove).toHaveFocus();
    await user.keyboard('{Home}');
    expect(rename).toHaveFocus();
    await user.keyboard('{End}');
    expect(remove).toHaveFocus();
  });

  it.each([['Enter', '{Enter}'], ['Space', ' ']])('chooses the focused item with %s, closes, and gives focus back to the button', async (_key, press) => {
    const { user, trigger, onSelect } = await open();
    await user.keyboard('{ArrowDown}');
    await user.keyboard(press);

    expect(onSelect).toHaveBeenCalledTimes(1);
    expect(onSelect).toHaveBeenCalledWith('delete');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
  });

  it('chooses an item by click and closes', async () => {
    const { user, onSelect } = await open();
    await user.click(screen.getByRole('menuitem', { name: 'Rename' }));
    expect(onSelect).toHaveBeenCalledWith('rename');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
  });

  it('does not choose a disabled item', async () => {
    const { user, onSelect } = await open();
    await user.click(screen.getByRole('menuitem', { name: 'Lock' }));
    expect(onSelect).not.toHaveBeenCalled();
    expect(screen.getByRole('menu')).toBeInTheDocument();
  });

  it('closes on Escape and returns focus to the button', async () => {
    const { user, trigger, onSelect } = await open();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('keeps the keys it uses from reaching a screen\'s own shortcuts', async () => {
    const shortcut = vi.fn();
    window.addEventListener('keydown', shortcut);
    try {
      const { user } = await open();
      await user.keyboard('{ArrowDown}{ArrowUp}{Home}{End}{Escape}');
      expect(shortcut).not.toHaveBeenCalled();

      // The same keys reach the window again once the menu is shut.
      await user.keyboard('{ArrowDown}');
      expect(shortcut).toHaveBeenCalledTimes(1);
    } finally {
      window.removeEventListener('keydown', shortcut);
    }
  });

  it('keeps a key it does not use from reaching a screen\'s own shortcuts while it has focus', async () => {
    const shortcut = vi.fn();
    window.addEventListener('keydown', shortcut);
    try {
      const { user } = await open();
      await user.keyboard('a');
      expect(shortcut).not.toHaveBeenCalled();
      expect(screen.getByRole('menu')).toBeInTheDocument();
    } finally {
      window.removeEventListener('keydown', shortcut);
    }
  });

  it('closes on Tab and gives focus back to the button', async () => {
    const { user, trigger, onSelect } = await open();
    await user.tab();
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
    expect(onSelect).not.toHaveBeenCalled();
  });

  it('focuses the menu itself when every item is disabled, and still closes on Escape', async () => {
    const user = userEvent.setup();
    render(
      <Menu label="Locked actions" trigger={<button type="button">Locked</button>}>
        <MenuItem disabled onSelect={vi.fn()}>Lock</MenuItem>
      </Menu>,
    );
    const trigger = screen.getByRole('button', { name: 'Locked' });
    await user.click(trigger);
    expect(screen.getByRole('menu', { name: 'Locked actions' })).toHaveFocus();

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
  });

  it('leaves focus on a field the chosen action reveals', async () => {
    const user = userEvent.setup();
    render(<HintMenu />);
    await user.click(screen.getByRole('button', { name: 'More' }));
    await user.keyboard('{Enter}');
    await nextTask();
    expect(screen.getByRole('textbox', { name: 'Hint' })).toHaveFocus();
  });

  it('gives focus back to the button when a dialog the chosen action opened closes', async () => {
    const user = userEvent.setup();
    render(<RenameMenu />);
    const trigger = screen.getByRole('button', { name: 'Actions' });
    await user.click(trigger);
    await user.keyboard('{Enter}');
    await nextTask();
    expect(screen.getByRole('dialog', { name: 'Rename row' })).toBeInTheDocument();

    await user.keyboard('{Escape}');
    await nextTask();
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(trigger).toHaveFocus();
  });
});
