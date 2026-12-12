import { useState } from 'react';

import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { ok, listFixture } from '../../__tests__/fixtures';
import { useReviewFiles } from '../../api/queries';
import { EMPTY_FILTER, type Filter } from '../../model/filter';
import { FilterBar, type FilterBarProps } from '../FilterBar';

/** The bar over a filter held in state, and the file list read through it, as the page wires them. */
function Page({ initial, ...props }: { initial: Filter } & Partial<FilterBarProps>) {
  const [filter, setFilter] = useState(initial);
  const files = useReviewFiles('r1', 's1', filter);
  return (
    <TooltipProvider delayDuration={0}>
      <FilterBar
        filter={filter}
        onChange={setFilter}
        languages={['rust', 'markdown']}
        hiddenBy={files.data?.hiddenBy ?? []}
        {...props}
      />
      <p data-testid="shown">{files.data?.files.length ?? '…'}</p>
    </TooltipProvider>
  );
}

function renderBar(initial: Filter = EMPTY_FILTER, props: Partial<FilterBarProps> = {}) {
  const gitReviewFiles = vi.fn().mockResolvedValue(ok(listFixture(['a.rs', 'b.rs'])));
  renderWithApi(<Page initial={initial} {...props} />, { gitReviewFiles });
  return { gitReviewFiles, user: userEvent.setup() };
}

const lastFilter = (gitReviewFiles: ReturnType<typeof vi.fn>) => gitReviewFiles.mock.lastCall?.[2] as Filter;

describe('the chips', () => {
  it('shows one for each rule in force, and none for a filter that holds none', async () => {
    renderBar({ ...EMPTY_FILTER, hideGenerated: true, statuses: ['added', 'modified'], include: ['src/**'] });
    const bar = screen.getByRole('group', { name: 'Filter' });
    expect(within(bar).getByText('Status: Added, Modified')).toBeInTheDocument();
    expect(within(bar).getByText('Include: src/**')).toBeInTheDocument();
    expect(within(bar).getByText('Hide generated')).toBeInTheDocument();
    await waitFor(() => expect(screen.getByTestId('shown')).toHaveTextContent('2'));
  });

  it('removes a rule with its ✕, and the list is read through the filter without it', async () => {
    const { gitReviewFiles, user } = renderBar({ ...EMPTY_FILTER, hideGenerated: true, hideViewed: true });
    await waitFor(() => expect(gitReviewFiles).toHaveBeenCalledTimes(1));
    await user.click(screen.getByRole('button', { name: 'Remove filter: Hide generated' }));
    expect(screen.queryByText('Hide generated')).not.toBeInTheDocument();
    expect(screen.getByText('Hide viewed')).toBeInTheDocument();
    await waitFor(() => expect(lastFilter(gitReviewFiles)).toEqual({ ...EMPTY_FILTER, hideViewed: true }));
  });

  it('opens a rule\'s editor from its chip, and a change reads the list again', async () => {
    const { gitReviewFiles, user } = renderBar({ ...EMPTY_FILTER, pathText: 'auth' });
    await waitFor(() => expect(gitReviewFiles).toHaveBeenCalledTimes(1));
    await user.click(screen.getByRole('button', { name: /Edit filter: Path contains/ }));
    const field = await screen.findByRole('textbox', { name: 'Path contains' });
    expect(field).toHaveValue('auth');
    await user.clear(field);
    await user.type(field, 'login');
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    await waitFor(() => expect(lastFilter(gitReviewFiles).pathText).toBe('login'));
    expect(screen.getByText('Path contains “login”')).toBeInTheDocument();
    expect(gitReviewFiles).toHaveBeenCalledTimes(2);
  });

  it('drops an edit that is cancelled', async () => {
    const { gitReviewFiles, user } = renderBar({ ...EMPTY_FILTER, pathText: 'auth' });
    await user.click(screen.getByRole('button', { name: /Edit filter: Path contains/ }));
    await user.type(await screen.findByRole('textbox', { name: 'Path contains' }), 'zzz');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.getByText('Path contains “auth”')).toBeInTheDocument();
    expect(gitReviewFiles).toHaveBeenCalledTimes(1);
  });
});

describe('+ Filter', () => {
  it('offers the rules that are not in force, and switches an on-or-off rule on at once', async () => {
    const { gitReviewFiles, user } = renderBar({ ...EMPTY_FILTER, hideGenerated: true });
    await user.click(screen.getByRole('button', { name: 'Filter' }));
    const items = (await screen.findAllByRole('menuitem')).map((item) => item.textContent);
    expect(items).toEqual([
      'Status',
      'Include paths',
      'Exclude paths',
      'Path contains',
      'Language',
      'Hide whitespace-only changes',
      'Hide viewed files',
      'Only files with discussions',
      'Only files with unresolved discussions',
    ]);
    await user.click(screen.getByRole('menuitem', { name: 'Hide viewed files' }));
    expect(screen.getByText('Hide viewed')).toBeInTheDocument();
    await waitFor(() => expect(lastFilter(gitReviewFiles)).toEqual({ ...EMPTY_FILTER, hideGenerated: true, hideViewed: true }));
  });

  it('asks for the value of a rule that has one, and adds it once it is applied', async () => {
    const { gitReviewFiles, user } = renderBar();
    await user.click(screen.getByRole('button', { name: 'Filter' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Status' }));
    const apply = await screen.findByRole('button', { name: 'Apply' });
    expect(apply).toBeDisabled();
    await user.click(screen.getByRole('checkbox', { name: 'Added' }));
    await user.click(screen.getByRole('checkbox', { name: 'Deleted' }));
    await user.click(apply);
    expect(screen.getByText('Status: Added, Deleted')).toBeInTheDocument();
    await waitFor(() => expect(lastFilter(gitReviewFiles).statuses).toEqual(['added', 'deleted']));
  });

  it('adds nothing when the editor is dismissed unapplied', async () => {
    const { gitReviewFiles, user } = renderBar();
    await user.click(screen.getByRole('button', { name: 'Filter' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Exclude paths' }));
    await user.type(await screen.findByRole('textbox', { name: 'Hide paths matching' }), '*.lock');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByText(/Exclude:/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: /Edit filter/ })).not.toBeInTheDocument();
    expect(gitReviewFiles).toHaveBeenCalledTimes(1);
  });

  it('reads patterns one to a line', async () => {
    const { gitReviewFiles, user } = renderBar();
    await user.click(screen.getByRole('button', { name: 'Filter' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Include paths' }));
    await user.type(await screen.findByRole('textbox', { name: 'Show only paths matching' }), 'src/**{Enter} docs/ {Enter}{Enter}src/**');
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    await waitFor(() => expect(lastFilter(gitReviewFiles).include).toEqual(['src/**', 'docs/']));
  });

  it('lets a language be picked from those in the list, with those already picked kept', async () => {
    const { gitReviewFiles, user } = renderBar({ ...EMPTY_FILTER, languages: ['go'] });
    await user.click(screen.getByRole('button', { name: /Edit filter: Language: Go/ }));
    expect(await screen.findByRole('checkbox', { name: 'Go' })).toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Rust' })).not.toBeChecked();
    expect(screen.getByRole('checkbox', { name: 'Markdown' })).not.toBeChecked();
    await user.click(screen.getByRole('checkbox', { name: 'Rust' }));
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    await waitFor(() => expect(lastFilter(gitReviewFiles).languages).toEqual(['go', 'rust']));
  });

  it('is gone when every rule is in force', () => {
    renderBar({
      statuses: ['added'],
      include: ['a'],
      exclude: ['b'],
      pathText: 'c',
      languages: ['rust'],
      hideGenerated: true,
      hideWhitespaceOnly: true,
      hideViewed: true,
      withDiscussionsOnly: true,
      withUnresolvedOnly: true,
    });
    expect(screen.queryByRole('button', { name: 'Filter' })).not.toBeInTheDocument();
  });
});

describe('from outside the bar', () => {
  it('opens a rule\'s editor on request, as the / key does', async () => {
    renderBar(EMPTY_FILTER, { request: { kind: 'pathText' } });
    expect(await screen.findByRole('textbox', { name: 'Path contains' })).toBeInTheDocument();
  });
});

describe('what the filter hid', () => {
  it('says how many, and why when asked', async () => {
    const gitReviewFiles = vi.fn().mockResolvedValue(
      ok(
        listFixture(['a.rs'], {
          total: 10,
          hiddenBy: [
            { reason: 'generated', count: 6 },
            { reason: 'viewed', count: 3 },
          ],
        }),
      ),
    );
    renderWithApi(<Page initial={{ ...EMPTY_FILTER, hideGenerated: true }} />, { gitReviewFiles });
    const hidden = await screen.findByText('9 hidden');
    await userEvent.setup().hover(hidden);
    expect(await screen.findByRole('tooltip')).toHaveTextContent('6 generated · 3 viewed');
  });

  it('says nothing when nothing was hidden', async () => {
    renderBar();
    await waitFor(() => expect(screen.getByTestId('shown')).toHaveTextContent('2'));
    expect(screen.queryByText(/hidden/)).not.toBeInTheDocument();
  });
});
