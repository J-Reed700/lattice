import { useState } from 'react';

import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { failed, ok, presetFixture, ROOT } from '../../__tests__/fixtures';
import { EMPTY_FILTER, type Filter } from '../../model/filter';
import { PresetMenu, PresetMenuDialogs, type PresetDialog } from '../PresetMenu';

const QUIET = presetFixture({ id: 'p1', name: 'Quiet', root: null, filter: { ...EMPTY_FILTER, hideGenerated: true } });
const MINE = presetFixture({ id: 'p2', name: 'Only here', root: ROOT, filter: { ...EMPTY_FILTER, hideViewed: true }, position: 1 });

/** The menu with its dialogs, kept where the toolbar keeps them. */
function Harness({ filter, onApply, root = ROOT }: { filter: Filter; onApply: (preset: Wire.PresetDto) => void; root?: string | null }) {
  const [dialog, setDialog] = useState<PresetDialog | null>(null);
  return (
    <>
      <PresetMenu root={root} filter={filter} onApply={onApply} onOpen={setDialog} />
      <PresetMenuDialogs root={root} repositoryName="lattice" filter={filter} dialog={dialog} onClose={() => setDialog(null)} />
    </>
  );
}

function renderMenu(options: { filter?: Filter; presets?: Wire.PresetDto[]; root?: string | null; api?: Parameters<typeof renderWithApi>[1] } = {}) {
  const onApply = vi.fn();
  const gitReviewPresets = vi.fn().mockResolvedValue(ok(options.presets ?? [QUIET, MINE]));
  renderWithApi(
    <TooltipProvider delayDuration={0}>
      <Harness filter={options.filter ?? EMPTY_FILTER} onApply={onApply} root={options.root} />
    </TooltipProvider>,
    { gitReviewPresets, ...options.api },
  );
  return { onApply, gitReviewPresets, user: userEvent.setup() };
}

const openMenu = async (user: ReturnType<typeof userEvent.setup>) => {
  await user.click(screen.getByRole('button', { name: 'Presets' }));
  return screen.findByRole('dialog', { name: 'Filter presets' });
};

const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

beforeEach(() => useToastStore.setState({ toasts: [] }));

describe('the preset list', () => {
  it('lists the repository\'s presets with the shared ones, marking the one in force', async () => {
    const { user, gitReviewPresets } = renderMenu({ filter: { ...EMPTY_FILTER, hideViewed: true } });
    const menu = await openMenu(user);
    expect(gitReviewPresets).toHaveBeenCalledWith(ROOT);
    await within(menu).findByRole('button', { name: /^Quiet/ });
    const only = within(menu).getByRole('button', { name: /^Only here/ });
    expect(only).toHaveTextContent('This repository');
    expect(within(menu).getByRole('button', { name: /^Quiet/ })).not.toHaveTextContent('This repository');
    // The check is there for the one in force, and kept as room for the others.
    expect(only.querySelector('svg')).not.toHaveClass('invisible');
    expect(within(menu).getByRole('button', { name: /^Quiet/ }).querySelector('svg')).toHaveClass('invisible');
  });

  it('applies a preset and closes', async () => {
    const { user, onApply } = renderMenu();
    const menu = await openMenu(user);
    await user.click(await within(menu).findByRole('button', { name: /^Quiet/ }));
    expect(onApply).toHaveBeenCalledWith(QUIET);
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Filter presets' })).not.toBeInTheDocument());
  });

  it('says so when there are none', async () => {
    const { user } = renderMenu({ presets: [] });
    const menu = await openMenu(user);
    expect(await within(menu).findByText(/No presets yet/)).toBeInTheDocument();
  });

  it('says why the list is missing', async () => {
    const { user } = renderMenu({ api: { gitReviewPresets: vi.fn().mockResolvedValue(failed('The database is locked.')) } });
    const menu = await openMenu(user);
    expect(await within(menu).findByRole('alert')).toHaveTextContent("Presets couldn't be loaded: The database is locked.");
  });
});

describe('saving the filter in force', () => {
  it('is not offered while no rule is in force', async () => {
    const { user } = renderMenu();
    const menu = await openMenu(user);
    expect(within(menu).getByRole('button', { name: 'Save as…' })).toBeDisabled();
  });

  it('keeps it for every repository unless asked to keep it here', async () => {
    const filter = { ...EMPTY_FILTER, hideViewed: true, include: ['src/**'] };
    const gitReviewSavePreset = vi.fn().mockResolvedValue(ok(presetFixture({ id: 'p3', name: 'Mine' })));
    const { user } = renderMenu({ filter, api: { gitReviewSavePreset } });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Save as…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Save filter as a preset' });
    await user.type(within(dialog).getByRole('textbox', { name: 'Name' }), '  Mine ');
    await user.click(within(dialog).getByRole('button', { name: 'Save' }));
    expect(gitReviewSavePreset).toHaveBeenLastCalledWith({ id: null, root: null, name: 'Mine', filter });
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());

    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Save as…' }));
    const again = await screen.findByRole('dialog', { name: 'Save filter as a preset' });
    await user.type(within(again).getByRole('textbox', { name: 'Name' }), 'Local');
    await user.click(within(again).getByRole('checkbox', { name: /Only for lattice/ }));
    await user.click(within(again).getByRole('button', { name: 'Save' }));
    expect(gitReviewSavePreset).toHaveBeenLastCalledWith({ id: null, root: ROOT, name: 'Local', filter });
  });

  it('omits the repository-only checkbox for forge-only reviews where root is null', async () => {
    const filter = { ...EMPTY_FILTER, hideViewed: true };
    const { user } = renderMenu({ filter, root: null });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Save as…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Save filter as a preset' });
    expect(within(dialog).queryByRole('checkbox')).not.toBeInTheDocument();
  });

  it('wants a name that is new to the list', async () => {
    const { user } = renderMenu({ filter: { ...EMPTY_FILTER, hideViewed: true } });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Save as…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Save filter as a preset' });
    expect(within(dialog).getByRole('button', { name: 'Save' })).toBeDisabled();
    await user.type(within(dialog).getByRole('textbox', { name: 'Name' }), 'quiet');
    expect(within(dialog).getByText('A preset with that name already exists.')).toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Save' })).toBeDisabled();
  });

  it('stays open and says why when it could not be saved', async () => {
    const { user } = renderMenu({
      filter: { ...EMPTY_FILTER, hideViewed: true },
      api: { gitReviewSavePreset: vi.fn().mockResolvedValue(failed('The database is locked.')) },
    });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Save as…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Save filter as a preset' });
    await user.type(within(dialog).getByRole('textbox', { name: 'Name' }), 'Fresh');
    await user.click(within(dialog).getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't save the preset", message: 'The database is locked.' }]));
    expect(screen.getByRole('dialog', { name: 'Save filter as a preset' })).toBeInTheDocument();
  });
});

describe('renaming and deleting', () => {
  it('renames a preset, keeping its filter and where it is available', async () => {
    const gitReviewSavePreset = vi.fn().mockResolvedValue(ok({ ...MINE, name: 'Here' }));
    const { user } = renderMenu({ api: { gitReviewSavePreset } });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Rename Only here' }));
    const dialog = await screen.findByRole('dialog', { name: 'Rename preset' });
    const name = within(dialog).getByRole('textbox', { name: 'Name' });
    expect(name).toHaveValue('Only here');
    await user.clear(name);
    await user.type(name, 'Here');
    await user.click(within(dialog).getByRole('button', { name: 'Rename' }));
    expect(gitReviewSavePreset).toHaveBeenCalledWith({ id: 'p2', root: ROOT, name: 'Here', filter: MINE.filter });
  });

  it('lets a preset keep its own name', async () => {
    const { user } = renderMenu();
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Rename Quiet' }));
    const dialog = await screen.findByRole('dialog', { name: 'Rename preset' });
    expect(within(dialog).queryByText('A preset with that name already exists.')).not.toBeInTheDocument();
    expect(within(dialog).getByRole('button', { name: 'Rename' })).toBeEnabled();
  });

  it('deletes a preset', async () => {
    const gitReviewDeletePreset = vi.fn().mockResolvedValue(ok(null));
    const { user } = renderMenu({ api: { gitReviewDeletePreset } });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Delete Quiet' }));
    expect(gitReviewDeletePreset).toHaveBeenCalledWith('p1');
  });

  it('says why a preset could not be deleted', async () => {
    const { user } = renderMenu({ api: { gitReviewDeletePreset: vi.fn().mockResolvedValue(failed('The database is locked.')) } });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Delete Quiet' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't delete that preset", message: 'The database is locked.' }]));
  });
});

describe('putting presets in order', () => {
  it('needs two or more', async () => {
    const { user } = renderMenu({ presets: [QUIET] });
    expect(within(await openMenu(user)).getByRole('button', { name: 'Order…' })).toBeDisabled();
  });

  it('moves one and saves the order of the whole list for the repository', async () => {
    let order = [QUIET, MINE];
    const gitReviewPresets = vi.fn(() => Promise.resolve(ok(order)));
    const gitReviewReorderPresets = vi.fn((_root: string | null, ids: string[]) => {
      order = ids.flatMap((id) => order.filter((preset) => preset.id === id));
      return Promise.resolve(ok(null));
    });
    const { user } = renderMenu({ api: { gitReviewPresets, gitReviewReorderPresets } });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Order…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Order presets' });
    await user.click(within(dialog).getByRole('button', { name: 'Move Quiet down' }));
    expect(gitReviewReorderPresets).toHaveBeenCalledWith(ROOT, ['p2', 'p1']);
    await waitFor(() =>
      expect(within(dialog).getAllByRole('listitem').map((item) => item.getAttribute('aria-label'))).toEqual(['1 of 2: Only here', '2 of 2: Quiet']),
    );
  });

  it('says why the order could not be saved', async () => {
    const { user } = renderMenu({ api: { gitReviewReorderPresets: vi.fn().mockResolvedValue(failed('The new order must list every preset once.')) } });
    await user.click(await within(await openMenu(user)).findByRole('button', { name: 'Order…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Order presets' });
    await user.click(within(dialog).getByRole('button', { name: 'Move Quiet down' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't change the order", message: 'The new order must list every preset once.' }]));
  });
});
