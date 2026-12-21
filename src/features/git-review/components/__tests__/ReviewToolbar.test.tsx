import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { renderWithApi } from '@/tests/renderWithApi';

import { commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { fileFixture, listFixture, ok, reviewFixture, ROOT } from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import { useDiscussionViewStore } from '../../stores/discussionViewStore';
import { useReviewViewStore } from '../../stores/reviewViewStore';
import { ReviewToolbar, type ReviewToolbarProps } from '../ReviewToolbar';

// The rest of the toolbar has its own tests; here it is the discussion step's controls.
vi.mock('../ComparisonTrigger', () => ({ ComparisonTrigger: () => null }));
vi.mock('../FilterBar', () => ({ FilterBar: () => null }));
vi.mock('../PresetMenu', () => ({ PresetMenu: () => null, PresetMenuDialogs: () => null }));
vi.mock('../ReviewMenu', () => ({ ReviewMenu: () => null, ReviewMenuDialogs: () => null }));
vi.mock('../ViewControls', () => ({ ViewControls: () => null }));
vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

type Api = Parameters<typeof renderWithApi>[1];

function Where() {
  const { pathname, search } = useLocation();
  return <output data-testid="where">{pathname + search}</output>;
}

function toolbar(over: Partial<ReviewToolbarProps> = {}, api: Api = {}) {
  const props: ReviewToolbarProps = {
    review: reviewFixture(),
    list: listFixture(['a.rs']),
    filter: EMPTY_FILTER,
    onFilterChange: vi.fn(),
    onPresetApply: vi.fn(),
    filterRequest: null,
    onFilterRequestHandled: vi.fn(),
    refreshing: false,
    onRefresh: vi.fn(),
    onDeleted: vi.fn(),
    fileListShown: true,
    onToggleFileList: vi.fn(),
    ...over,
  };
  const user = userEvent.setup();
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <MemoryRouter>
        <ReviewToolbar {...props} />
        <Where />
      </MemoryRouter>
    </TooltipProvider>,
    api,
  );
  return { props, user, ...view };
}

const initialView = useReviewViewStore.getInitialState();
const initialDiscussions = useDiscussionViewStore.getInitialState();

beforeEach(() => {
  useReviewViewStore.setState(initialView, true);
  useDiscussionViewStore.setState(initialDiscussions, true);
});

describe('the chat buttons', () => {
  it('are not there until the page gives the toolbar something to do with them', () => {
    toolbar();
    expect(screen.queryByRole('button', { name: 'Chat' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Review with AI' })).toBeNull();
  });

  it('show the chat button as pressed while the chat is open, with its key in the tooltip text, and toggle it', async () => {
    const onToggleChat = vi.fn();
    const { user, unmount } = toolbar({ onToggleChat, chatOpen: true });
    const button = screen.getByRole('button', { name: 'Chat' });
    expect(button).toHaveAttribute('aria-pressed', 'true');
    expect(button).toHaveAttribute('title', 'Show or hide the chat (⌘J)');
    await user.click(button);
    expect(onToggleChat).toHaveBeenCalledTimes(1);
    unmount();
    toolbar({ onToggleChat, chatOpen: false });
    expect(screen.getByRole('button', { name: 'Chat' })).toHaveAttribute('aria-pressed', 'false');
  });

  it('start a review with the model from the toolbar', async () => {
    const onReviewWithAi = vi.fn();
    const { user } = toolbar({ onReviewWithAi });
    await user.click(screen.getByRole('button', { name: 'Review with AI' }));
    expect(onReviewWithAi).toHaveBeenCalledTimes(1);
  });

  it('leave the model\'s review alone while one is being prepared', async () => {
    const onReviewWithAi = vi.fn();
    const { user } = toolbar({ onReviewWithAi, reviewWithAiBusy: true });
    const button = screen.getByRole('button', { name: 'Review with AI' });
    expect(button).toBeDisabled();
    await user.click(button);
    expect(onReviewWithAi).not.toHaveBeenCalled();
  });
});

describe('Accept all drafts', () => {
  const drafted = [
    discussionFixture({ id: 'd1', comments: [commentFixture(), draftFixture({ id: 'c-a' })] }),
    discussionFixture({ id: 'd2', comments: [draftFixture({ id: 'c-b' })] }),
    discussionFixture({ id: 'd3', state: 'resolved', comments: [commentFixture({ id: 'c-c' })] }),
  ];

  it('is not there while the review has no drafts, and the discussions are not read for it', () => {
    const gitReviewDiscussions = vi.fn();
    toolbar({ review: reviewFixture({ draftComments: 0 }) }, { gitReviewDiscussions });
    expect(screen.queryByRole('button', { name: /Accept all drafts/ })).toBeNull();
    expect(gitReviewDiscussions).not.toHaveBeenCalled();
  });

  it('accepts every draft of the review at once, and says how many there are', async () => {
    const gitReviewDiscussions = vi.fn().mockResolvedValue(ok(drafted));
    const gitReviewAcceptDrafts = vi.fn().mockResolvedValue(ok(null));
    const { user } = toolbar({ review: reviewFixture({ draftComments: 2 }) }, { gitReviewDiscussions, gitReviewAcceptDrafts });
    expect(gitReviewDiscussions).toHaveBeenCalledWith('r1', null);
    const button = screen.getByRole('button', { name: 'Accept all drafts (2)' });
    // Until the drafts are read there are none to take.
    await waitFor(() => expect(button).toBeEnabled());
    await user.click(button);
    expect(gitReviewAcceptDrafts).toHaveBeenCalledWith(['c-a', 'c-b']);
  });
});

describe('Hide resolved', () => {
  it('is a toggle that hides resolved discussions from the columns, and shows them again', async () => {
    const { user } = toolbar();
    const button = screen.getByRole('button', { name: 'Hide resolved discussions' });
    expect(button).not.toHaveAttribute('aria-pressed');
    await user.click(button);
    expect(useDiscussionViewStore.getState().hideResolved).toBe(true);
    expect(screen.getByRole('button', { name: 'Hide resolved discussions' })).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByRole('button', { name: 'Hide resolved discussions' }));
    expect(useDiscussionViewStore.getState().hideResolved).toBe(false);
  });
});

describe('Refresh', () => {
  it('says in its tooltip why it is lit', () => {
    toolbar({
      review: reviewFixture({ staleness: { stale: true, headMoved: true, filesChanged: false, newCommits: 2 } }),
    });
    expect(screen.getByRole('button', { name: 'Refresh' })).toHaveAttribute('title', 'Head moved · 2 new commits (r)');
  });
});

describe('the switch between Explorer and Reviewer', () => {
  const files = listFixture([fileFixture('src/a.rs'), fileFixture('src/gone.rs', { status: 'deleted' }), fileFixture('src/b.rs')]);

  it('is the first thing in the toolbar, at the Reviewer', () => {
    toolbar();
    expect(screen.getByRole('tab', { name: 'Reviewer' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.getByRole('tab', { name: 'Explorer' })).toHaveAttribute('aria-selected', 'false');
  });

  it('flips to Explorer with the folder alone when the reader is in no file', async () => {
    const { user } = toolbar({ list: files });
    await user.click(screen.getByRole('tab', { name: 'Explorer' }));
    expect(screen.getByTestId('where')).toHaveTextContent(`/explorer?root=${encodeURIComponent(ROOT)}`);
    expect(screen.getByTestId('where').textContent).not.toContain('path=');
  });

  it('carries the file the reader is in', async () => {
    const { user } = toolbar({ list: files });
    act(() => useReviewViewStore.getState().setFocusedPath('src/b.rs'));
    await user.click(screen.getByRole('tab', { name: 'Explorer' }));
    expect(screen.getByTestId('where')).toHaveTextContent(`/explorer?root=${encodeURIComponent(ROOT)}&path=src%2Fb.rs`);
    expect(screen.getByTestId('where').textContent).not.toContain('line=');
  });

  it('carries the first line picked in the new version of that file, and none picked in the old version', async () => {
    const { user, unmount } = toolbar({ list: files });
    act(() => {
      useReviewViewStore.getState().setFocusedPath('src/a.rs');
      useReviewViewStore.getState().setSelection({ path: 'src/a.rs', side: 'head', startLine: 12, lineCount: 3 });
    });
    await user.click(screen.getByRole('tab', { name: 'Explorer' }));
    expect(screen.getByTestId('where')).toHaveTextContent('&path=src%2Fa.rs&line=12');
    unmount();
    const second = toolbar({ list: files });
    act(() => useReviewViewStore.getState().setSelection({ path: 'src/a.rs', side: 'base', startLine: 4, lineCount: 1 }));
    await second.user.click(screen.getByRole('tab', { name: 'Explorer' }));
    expect(screen.getByTestId('where').textContent).not.toContain('line=');
  });

  it('carries no file for one the change deleted, and no folder for a review that has none', async () => {
    const { user, unmount } = toolbar({ list: files });
    act(() => useReviewViewStore.getState().setFocusedPath('src/gone.rs'));
    await user.click(screen.getByRole('tab', { name: 'Explorer' }));
    expect(screen.getByTestId('where').textContent).not.toContain('path=');
    unmount();
    const second = toolbar({ review: reviewFixture({ root: null }) });
    await second.user.click(screen.getByRole('tab', { name: 'Explorer' }));
    expect(screen.getByTestId('where')).toHaveTextContent(/^\/explorer$/);
  });
});

describe('Submit review', () => {
  it('is not in the toolbar: it is in the line under the columns, which a folded toolbar leaves in view', () => {
    toolbar();
    expect(screen.queryByRole('button', { name: /Submit review/ })).toBeNull();
  });
});

describe('the Edit toggle', () => {
  it('is not there until the page gives the toolbar something to do with it', () => {
    toolbar();
    expect(screen.queryByRole('button', { name: /^Edit/ })).toBeNull();
  });

  it('shows whether Edit is on, and turns it on and off', async () => {
    const onToggleEdit = vi.fn();
    const { user, unmount } = toolbar({ onToggleEdit, editing: false });
    const toggle = screen.getByRole('button', { name: 'Edit' });
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    await user.click(toggle);
    expect(onToggleEdit).toHaveBeenCalledOnce();
    unmount();
    toolbar({ onToggleEdit, editing: true });
    expect(screen.getByRole('button', { name: 'Editing' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('is off, with the reason, when the page says Edit cannot be turned on', () => {
    toolbar({ onToggleEdit: vi.fn(), editBlocked: 'This review compares commits, which are history' });
    const toggle = screen.getByRole('button', { name: 'Edit' });
    expect(toggle).toBeDisabled();
    expect(toggle).toHaveAttribute('title', 'This review compares commits, which are history');
  });

  it('says when something is not saved', () => {
    toolbar({ onToggleEdit: vi.fn(), editing: true, editDirty: true });
    expect(screen.getByRole('button', { name: 'Editing (unsaved)' })).toBeInTheDocument();
  });
});

describe('domain-agnostic review toolbar', () => {
  it('shows a Document source pill, lens picker, and hides Explorer switch for standalone documents', () => {
    toolbar({
      review: reviewFixture({
        root: null,
        title: 'Q3 Strategy Memo',
        comparison: { mode: 'document', head: { kind: 'file', path: '/docs/memo.md' } },
        lens: { kind: 'editorial', name: null, rubric: null },
        filesChanged: 1,
      }),
    });
    expect(screen.getByText('Document')).toBeInTheDocument();
    expect(screen.getByText('Q3 Strategy Memo')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Review lens: Editorial' })).toBeInTheDocument();
    expect(screen.queryByRole('tab', { name: 'Explorer' })).toBeNull();
  });

  it('shows a Redline source pill and comparison summary for document comparisons', () => {
    toolbar({
      review: reviewFixture({
        root: null,
        title: 'Vendor MSA Redline',
        comparison: {
          mode: 'document_comparison',
          base: { kind: 'file', path: '/docs/v1.docx' },
          head: { kind: 'file', path: '/docs/v2.docx' },
        },
        lens: { kind: 'contract', name: null, rubric: null },
        filesChanged: 1,
      }),
    });
    expect(screen.getByText('Redline')).toBeInTheDocument();
    expect(screen.getByText('v1.docx → v2.docx')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Review lens: Contract' })).toBeInTheDocument();
  });
});
