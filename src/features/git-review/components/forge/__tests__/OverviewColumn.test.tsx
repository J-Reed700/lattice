import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';

import '@/tests/interactionDom';

import {
  capabilitiesFixture,
  changeRequestFixture,
  linkedFixture,
  linkedReviewFixture,
  READ_ONLY_CAPABILITIES,
  renderLinked,
  syncFixture,
  userFixture,
} from './forgeFixtures';
import { failed, ok } from '../../../__tests__/fixtures';
import { forgeLabels } from '../../../model/forgeLabels';
import { useForgeViewStore } from '../../../stores/forgeViewStore';
import { OverviewColumn } from '../OverviewColumn';

vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content, images }: { content: string; images?: readonly unknown[] }) => (
    <div data-testid="markdown" data-figures={images?.length}>
      {content}
    </div>
  ),
}));

const review = linkedReviewFixture({ added: 412, removed: 97, filesChanged: 23 });
const comment = (id: string, at: number, bodyMd: string): Wire.TimelineItemDto => ({
  kind: 'comment',
  id,
  author: userFixture({ login: 'alice', name: 'Alice Ng' }),
  bodyMd,
  at,
  webUrl: `https://git.example.com/n/${id}`,
});

const timeline: Wire.TimelineItemDto[] = [
  { kind: 'commits', count: 2, headSha: 'c'.repeat(40), at: 3_000 },
  comment('t1', 1_000, 'Ready for review'),
  { kind: 'review', author: userFixture(), verdict: 'approved', bodyMd: '', at: 2_000 },
];

type Api = NonNullable<NonNullable<Parameters<typeof renderLinked>[1]>['api']>;

function show(over: Parameters<typeof renderLinked>[1] = {}, api: Api = {}) {
  const gitReviewTimeline = vi.fn().mockResolvedValue(ok({ items: timeline, truncated: false }));
  const view = renderLinked(<OverviewColumn review={review} />, { api: { gitReviewTimeline, ...api }, ...over });
  return { ...view, gitReviewTimeline, user: userEvent.setup() };
}

beforeEach(() => {
  useForgeViewStore.setState(useForgeViewStore.getInitialState(), true);
});

/** The header's own part of the column, apart from the conversation that comes after it. */
const header = () => screen.getByRole('heading', { name: 'Add column strip' }).parentElement as HTMLElement;

describe('the header', () => {
  it('says which change request it is, where it stands, who wrote it and between which branches', () => {
    show();
    expect(within(header()).getByText('Merge request !12')).toBeInTheDocument();
    expect(within(header()).getByText('Open', { selector: 'span' })).toBeInTheDocument();
    expect(within(header()).getByText('Alice Ng')).toBeInTheDocument();
    expect(within(header()).getByText('feat/review')).toBeInTheDocument();
    expect(within(header()).getByText('main')).toBeInTheDocument();
  });

  it('counts its commits and the lines and files of the round on screen', () => {
    show();
    expect(screen.getByText('3 commits')).toBeInTheDocument();
    expect(screen.getByText('+412 −97')).toBeInTheDocument();
    expect(screen.getByText('23 files')).toBeInTheDocument();
  });

  it('shows whether the checks pass, with a way to open them, and who has reviewed it and what they said', () => {
    show();
    expect(screen.getByText('Pipeline:')).toBeInTheDocument();
    expect(screen.getByText('11 passed · 1 failing')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Open pipeline on GitLab' })).toHaveAttribute('href', 'https://git.example.com/team/app/-/pipelines/9');
    const reviewers = screen.getByText('Reviewers').parentElement as HTMLElement;
    expect(within(reviewers).getByText('Bob Stone')).toBeInTheDocument();
    expect(within(reviewers).getByText('Approved')).toBeInTheDocument();
    expect(within(reviewers).getByText('Requested changes')).toBeInTheDocument();
  });

  it('lists its labels and links to the change request on its host', () => {
    show();
    const labels = screen.getByRole('list', { name: 'Labels' });
    expect(within(labels).getAllByRole('listitem').map((item) => item.textContent)).toEqual(['ui', 'review']);
    expect(screen.getByRole('link', { name: /Open on GitLab/ })).toHaveAttribute(
      'href',
      'https://git.example.com/team/app/-/merge_requests/12',
    );
  });

  it('leaves out the rows it has nothing for', () => {
    show({ linked: linkedFixture({ changeRequest: changeRequestFixture({ checks: null, reviewers: [], labels: [] }) }) });
    expect(screen.queryByText('Pipeline:')).not.toBeInTheDocument();
    expect(screen.queryByText('Reviewers')).not.toBeInTheDocument();
    expect(screen.queryByRole('list', { name: 'Labels' })).not.toBeInTheDocument();
  });

  it('uses the words of the forge it is told of, and the neutral ones when it is told of none', () => {
    show({ linked: linkedFixture({ labels: forgeLabels('github') }) });
    expect(screen.getByText('Pull request !12')).toBeInTheDocument();
    expect(screen.getByText('Checks:')).toBeInTheDocument();
  });
});

describe('the description', () => {
  it('is drawn from the Markdown, with no picture until the reader asks for it', () => {
    show();
    const description = screen.getByRole('region', { name: 'Description' });
    expect(within(description).getByTestId('markdown')).toHaveTextContent('Adds the strip.');
    // The picture is a reference, so the viewer has no address of its own to load.
    expect(within(description).getByTestId('markdown')).toHaveTextContent('![shot](img-1)');
    expect(within(description).getByTestId('markdown')).toHaveAttribute('data-figures', '0');
    expect(within(description).getByRole('button', { name: 'Load 1 image' })).toBeInTheDocument();
  });

  it('has the backend fetch the pictures when asked, and draws what it returns', async () => {
    const gitReviewLoadRemoteImage = vi.fn().mockResolvedValue(ok('data:image/png;base64,AAAA'));
    const { user } = show({}, { gitReviewLoadRemoteImage });
    expect(gitReviewLoadRemoteImage).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Load 1 image' }));
    expect(gitReviewLoadRemoteImage).toHaveBeenCalledWith('r1', 'https://img.test/a.png');
    const description = screen.getByRole('region', { name: 'Description' });
    await waitFor(() => expect(within(description).getByTestId('markdown')).toHaveAttribute('data-figures', '1'));
    expect(screen.queryByRole('button', { name: /Load \d+ image/ })).not.toBeInTheDocument();
  });

  it('says so when a picture could not be fetched', async () => {
    const { user } = show({}, { gitReviewLoadRemoteImage: vi.fn().mockResolvedValue(failed('Not an image')) });
    await user.click(screen.getByRole('button', { name: 'Load 1 image' }));
    expect(await screen.findByText("1 image couldn't be loaded.")).toBeInTheDocument();
  });

  it('says there is none when the description is empty', () => {
    show({ linked: linkedFixture({ changeRequest: changeRequestFixture({ descriptionMd: '' }) }) });
    expect(screen.getByText('No description.')).toBeInTheDocument();
  });
});

describe('the conversation', () => {
  it('reads oldest first: comments, verdicts and pushes', async () => {
    show();
    const conversation = await screen.findByRole('list', { name: 'Conversation' });
    const items = within(conversation).getAllByRole('listitem');
    expect(items).toHaveLength(3);
    expect(items[0]).toHaveTextContent('Alice Ng');
    expect(items[0]).toHaveTextContent('Ready for review');
    expect(items[1]).toHaveTextContent('Bob Stone approved');
    expect(items[2]).toHaveTextContent('2 commits pushed');
  });

  it('says so when nothing has been said', async () => {
    show({}, { gitReviewTimeline: vi.fn().mockResolvedValue(ok({ items: [], truncated: false })) });
    expect(await screen.findByText('Nothing has been said here yet.')).toBeInTheDocument();
  });

  it('says when the host holds more than Lattice reads, and where the rest is', async () => {
    show({}, { gitReviewTimeline: vi.fn().mockResolvedValue(ok({ items: timeline, truncated: true })) });
    expect(await screen.findByText('The conversation is longer than Lattice reads. The newest entries are on GitLab.')).toBeInTheDocument();
  });

  it('says nothing of that when it has read all of it', async () => {
    show();
    await screen.findByRole('list', { name: 'Conversation' });
    expect(screen.queryByText(/longer than Lattice reads/)).not.toBeInTheDocument();
  });

  it('shows the host’s reason when it could not be read', async () => {
    show({}, { gitReviewTimeline: vi.fn().mockResolvedValue(failed('Rate limited')) });
    expect(await screen.findByRole('alert')).toHaveTextContent("The conversation couldn't be read: Rate limited");
  });
});

describe('writing', () => {
  it.each([
    ['a host that can be written to', capabilitiesFixture(), true],
    ['a host that can only be read', READ_ONLY_CAPABILITIES, false],
  ])('offers a comment on the change request for %s: %s', async (_name, capabilities, offered) => {
    show({ linked: linkedFixture({ capabilities, changeRequest: changeRequestFixture({ capabilities }) }) });
    await screen.findByRole('list', { name: 'Conversation' });
    if (offered) expect(screen.getByRole('form', { name: 'Comment on this merge request' })).toBeInTheDocument();
    else expect(screen.queryByRole('form', { name: /Comment on this/ })).not.toBeInTheDocument();
  });
});

describe('syncing', () => {
  it('syncs when the reader asks, and says it is syncing meanwhile', async () => {
    const syncNow = vi.fn().mockResolvedValue(undefined);
    const { user } = show({ linked: linkedFixture({ sync: syncFixture({ syncNow }) }) });
    await user.click(screen.getByRole('button', { name: 'Sync now' }));
    expect(syncNow).toHaveBeenCalledTimes(1);
  });

  it('is not offered a second sync while one is under way', () => {
    show({ linked: linkedFixture({ sync: syncFixture({ status: { state: 'syncing' } }) }) });
    expect(screen.getByRole('button', { name: 'Syncing…' })).toBeDisabled();
  });
});

describe('before the change request has loaded', () => {
  it('says it is being read', () => {
    show({ linked: linkedFixture({ changeRequest: undefined, capabilities: null }) });
    expect(screen.getByRole('status')).toHaveTextContent('Reading the merge request…');
  });

  it('says why it could not be', () => {
    show({ linked: linkedFixture({ changeRequest: undefined, capabilities: null, problem: 'No token for git.example.com' }) });
    expect(screen.getByRole('alert')).toHaveTextContent("The merge request couldn't be read: No token for git.example.com");
  });
});

describe('its place on the page', () => {
  it('folds to a strip that opens it again', async () => {
    const { user } = show();
    await user.click(screen.getByRole('button', { name: 'Fold the overview' }));
    expect(useForgeViewStore.getState().overview).toBe('collapsed');
  });

  it('shows as a strip when folded, which names the change request and opens it', async () => {
    useForgeViewStore.setState({ overview: 'collapsed' });
    const { user } = show();
    expect(screen.getByRole('region', { name: 'Overview, folded' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /Show the overview of merge request !12/ }));
    expect(useForgeViewStore.getState().overview).toBe('pinned');
  });

  it('is not there at all when hidden, or outside a linked review', () => {
    useForgeViewStore.setState({ overview: 'hidden' });
    const { unmount } = show();
    expect(screen.queryByRole('region', { name: /Overview/ })).not.toBeInTheDocument();
    unmount();
    useForgeViewStore.setState({ overview: 'pinned' });
    show({ linked: null });
    expect(screen.queryByRole('region', { name: /Overview/ })).not.toBeInTheDocument();
  });
});
