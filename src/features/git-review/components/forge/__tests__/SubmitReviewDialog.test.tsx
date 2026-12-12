import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';
import { setDraft } from '@/shared/drafts/drafts';
import { ErrorCode } from '@/types/api/errorCodes';

import '@/tests/interactionDom';

import {
  capabilitiesFixture,
  forgeCommentFixture,
  forgeThreadFixture,
  linkedFixture,
  linkedReviewFixture,
  NO_REQUEST_CHANGES,
  ownCommentFixture,
  renderLinked,
  syncFixture,
} from './forgeFixtures';
import { anchorFixture, discussionFixture, draftFixture } from '../../../__tests__/discussionFixtures';
import { ok, reviewFixture } from '../../../__tests__/fixtures';
import { SubmitReviewDialog } from '../SubmitReviewDialog';

const review = linkedReviewFixture();

const pending = (id: string, body: string, over: Partial<Wire.CommentDto> = {}) =>
  ownCommentFixture({ id, body, publishState: 'pending', ...over });

/** What is waiting: a comment on lines, a reply on the host's thread, one whose lines have gone, and what must never be listed. */
const discussions = (): Wire.DiscussionDto[] => [
  discussionFixture({ id: 'd1', anchor: anchorFixture({ path: 'src/a.rs', startLine: 4, lineCount: 2 }), comments: [pending('c1', 'Fix the loop')] }),
  forgeThreadFixture({ id: 'd2', anchor: anchorFixture({ path: 'src/b.rs', startLine: 9, lineCount: 1 }), comments: [forgeCommentFixture(), pending('c2', 'Yes, clamp it')] }),
  discussionFixture({
    id: 'd3',
    anchor: anchorFixture({ path: 'src/c.rs', startLine: 1, lineCount: 1 }),
    anchorStatus: 'outdated',
    comments: [pending('c3', 'Old remark')],
  }),
  // Not the reader's yet, only in Lattice, or already on the host: none of them is in a review.
  discussionFixture({ id: 'd4', comments: [draftFixture({ id: 'draft', publishState: 'pending' }), ownCommentFixture({ id: 'kept', publishState: 'local' })] }),
  discussionFixture({ id: 'd5', comments: [ownCommentFixture({ id: 'done', publishState: 'published' })] }),
];

const outcome = (over: Partial<Wire.SubmitOutcomeDto> = {}): Wire.SubmitOutcomeDto => ({
  published: 3,
  failed: [],
  resolveErrors: [],
  verdictApplied: true,
  verdictError: null,
  webUrl: 'https://git.example.com/team/app/-/merge_requests/12#review',
  ...over,
});

type Rendered = NonNullable<Parameters<typeof renderLinked>[1]>;

function open(rendered: Rendered = {}, list: Wire.DiscussionDto[] = discussions()) {
  const onClose = vi.fn();
  const api = { gitReviewDiscussions: vi.fn().mockResolvedValue(ok(list)), ...rendered.api };
  const view = renderLinked(<SubmitReviewDialog review={review} onClose={onClose} />, { ...rendered, api });
  return { ...view, api, onClose, user: userEvent.setup() };
}

const dialog = () => screen.getByRole('dialog', { name: 'Submit review' });
const listed = () => within(screen.getByRole('list', { name: 'Comments that will be published' })).getAllByRole('listitem');

beforeEach(() => {
  setDraft('git-review:submit:r1', '');
});

describe('what will be published', () => {
  it('lists the comments gathered, where each will land, in the order they will be read', async () => {
    open();
    expect(await screen.findByText('3 comments will be published')).toBeInTheDocument();
    const items = listed();
    expect(items).toHaveLength(3);
    expect(items[0]).toHaveTextContent('src/a.rs, lines 4–5 (head)');
    expect(items[0]).toHaveTextContent('Fix the loop');
    expect(items[1]).toHaveTextContent('Reply to Bob Stone · src/b.rs, line 9 (head)');
    expect(items[1]).toHaveTextContent('Yes, clamp it');
    expect(items[2]).toHaveTextContent('src/c.rs');
  });

  it('never lists a model’s draft, a comment kept to Lattice, or one already published', async () => {
    open();
    await screen.findByText('3 comments will be published');
    const text = dialog().textContent ?? '';
    expect(text).not.toContain('This could overflow.');
    expect(text).not.toContain('Why not a `Vec` here?');
  });

  it('says what the review will carry when nothing is waiting', async () => {
    open({}, []);
    expect(await screen.findByText('No comments are waiting. The review will carry only its summary and verdict.')).toBeInTheDocument();
  });

  it('says replies go first when there is one', async () => {
    open();
    expect(await screen.findByText('Replies post first, one by one, and then the review with the rest.')).toBeInTheDocument();
  });

  it('flags a comment that cannot be placed and offers to leave it out of the review', async () => {
    const gitReviewSetPublishMode = vi.fn().mockResolvedValue(ok(null));
    const { user } = open({ api: { gitReviewSetPublishMode } });
    await screen.findByText('3 comments will be published');
    const flagged = listed()[2] as HTMLElement;
    expect(flagged).toHaveTextContent("The lines this was written on have changed since. It can't be placed on the host.");
    await user.click(within(flagged).getByRole('button', { name: 'Leave out' }));
    expect(gitReviewSetPublishMode).toHaveBeenCalledWith(['c3'], 'local');
    expect(within(listed()[0] as HTMLElement).queryByRole('button', { name: 'Leave out' })).not.toBeInTheDocument();
  });
});

describe('a comment whose lines are gone', () => {
  it('can be posted as a comment on its file, and the choice taken back', async () => {
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue(ok(outcome()));
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    const flagged = listed()[2] as HTMLElement;
    await user.click(within(flagged).getByRole('button', { name: 'Post as file comment' }));
    expect(flagged).toHaveTextContent('It will be posted as a comment on the file.');
    expect(within(flagged).queryByRole('button', { name: 'Leave out' })).not.toBeInTheDocument();
    await user.click(within(flagged).getByRole('button', { name: 'Undo' }));
    expect(flagged).toHaveTextContent("It can't be placed on the host.");

    await user.click(within(flagged).getByRole('button', { name: 'Post as file comment' }));
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(gitReviewSubmitForgeReview).toHaveBeenCalledWith('r1', '', 'comment', ['c3']);
  });

  it('is only left out, or left to the host to refuse, where the host takes no comment on a file', async () => {
    open({ linked: linkedFixture({ capabilities: capabilitiesFixture({ fileComments: false }) }) });
    await screen.findByText('3 comments will be published');
    const flagged = listed()[2] as HTMLElement;
    expect(within(flagged).queryByRole('button', { name: 'Post as file comment' })).not.toBeInTheDocument();
    expect(within(flagged).getByRole('button', { name: 'Leave out' })).toBeInTheDocument();
  });

  it('is not flagged for a reply to a thread that is on the host: the thread has its place there', async () => {
    open({}, [
      forgeThreadFixture({ id: 'd9', anchorStatus: 'outdated', comments: [forgeCommentFixture(), pending('c9', 'Agreed')] }),
    ]);
    await screen.findByText('1 comment will be published');
    expect(within(listed()[0] as HTMLElement).queryByRole('button', { name: 'Leave out' })).not.toBeInTheDocument();
  });
});

describe('the verdict', () => {
  it.each([
    ['approve and request changes', capabilitiesFixture(), ['Comment', 'Approve', 'Request changes']],
    ['approve only', NO_REQUEST_CHANGES, ['Comment', 'Approve']],
    ['neither', capabilitiesFixture({ approve: false, requestChanges: false }), ['Comment']],
  ])('offers what a host that allows %s offers', async (_name, capabilities, expected) => {
    open({ linked: linkedFixture({ capabilities }) });
    await screen.findByText('3 comments will be published');
    const group = screen.getByRole('group', { name: 'Verdict' });
    expect(within(group).getAllByRole('radio').map((radio) => radio.parentElement?.textContent)).toEqual(expected);
    expect(within(group).getByRole('radio', { name: 'Comment' })).toBeChecked();
  });

  it('sends the summary and the verdict with the review', async () => {
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue(ok(outcome()));
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.type(screen.getByRole('textbox', { name: 'Summary' }), 'Mostly good');
    await user.click(screen.getByRole('radio', { name: 'Request changes' }));
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(gitReviewSubmitForgeReview).toHaveBeenCalledWith('r1', 'Mostly good', 'requestChanges', []);
  });

  it('has nothing to send until there is a comment, a summary or a verdict', async () => {
    const { user } = open({}, []);
    await screen.findByText('No comments are waiting. The review will carry only its summary and verdict.');
    const submit = screen.getByRole('button', { name: 'Submit review' });
    expect(submit).toBeDisabled();
    await user.type(screen.getByRole('textbox', { name: 'Summary' }), 'Looks fine');
    expect(submit).toBeEnabled();
    await user.clear(screen.getByRole('textbox', { name: 'Summary' }));
    expect(submit).toBeDisabled();
    await user.click(screen.getByRole('radio', { name: 'Approve' }));
    expect(submit).toBeEnabled();
  });
});

describe('submitting', () => {
  it('ends on the host’s link, and says what went', async () => {
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue(ok(outcome()));
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(await screen.findByText('Published 3 comments and your verdict.')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: /Open on GitLab/ })).toHaveAttribute('href', 'https://git.example.com/team/app/-/merge_requests/12#review');
    expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Done' })).toBeInTheDocument();
  });

  it('says when the review went but its verdict did not, and which replies could not resolve their threads', async () => {
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue(
      ok(
        outcome({
          verdictApplied: false,
          verdictError: 'You cannot approve your own merge request.',
          resolveErrors: [{ commentId: 'c2', error: 'The thread is already resolved.' }],
        }),
      ),
    );
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(await screen.findByText('Published 3 comments.')).toBeInTheDocument();
    expect(screen.getByRole('alert')).toHaveTextContent("Your verdict didn't go: You cannot approve your own merge request.");
    expect(screen.getByText(/Reply to Bob Stone · src\/b\.rs, line 9 \(head\) posted, but its thread wasn't resolved: The thread is already resolved\./)).toBeInTheDocument();
  });

  it('ends with no link when the host gave none', async () => {
    const { user } = open({ api: { gitReviewSubmitForgeReview: vi.fn().mockResolvedValue(ok(outcome({ webUrl: null }))) } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    await screen.findByText('Published 3 comments and your verdict.');
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
  });

  it('says it is publishing while the host answers, and cannot be sent twice', async () => {
    let finish: (value: unknown) => void = () => undefined;
    const gitReviewSubmitForgeReview = vi.fn().mockReturnValue(new Promise((resolve) => (finish = resolve)));
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(await screen.findByText('Publishing 3 comments…', { selector: 'p' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Publishing…' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Cancel' })).toBeDisabled();
    await act(async () => {
      finish(ok(outcome()));
    });
  });

  it('says what posted and what did not when part of it failed, and a retry sends the review again for the rest', async () => {
    const gitReviewSubmitForgeReview = vi
      .fn()
      .mockResolvedValueOnce(ok(outcome({ published: 2, verdictApplied: false, failed: [{ commentId: 'c3', error: 'The lines are not in the diff' }] })))
      .mockResolvedValueOnce(ok(outcome({ published: 1 })));
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Submit review' }));

    const alert = await screen.findByRole('alert');
    expect(alert).toHaveTextContent("Published 2 comments. 1 comment didn't go.");
    expect(alert).toHaveTextContent('src/c.rs, line 1 (head): The lines are not in the diff');
    expect(alert).toHaveTextContent('What posted stays posted. Retry sends only the rest.');

    await user.click(screen.getByRole('button', { name: 'Retry' }));
    expect(gitReviewSubmitForgeReview).toHaveBeenCalledTimes(2);
    expect(gitReviewSubmitForgeReview).toHaveBeenLastCalledWith('r1', '', 'comment', []);
    expect(await screen.findByText('Published 1 comment and your verdict.')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Retry' })).not.toBeInTheDocument();
  });

  it('shows what the host refused with, and can be tried again', async () => {
    const gitReviewSubmitForgeReview = vi
      .fn()
      .mockResolvedValueOnce({ ok: false, error: 'GitLab is down', details: { code: ErrorCode.HTTP_STATUS, message: 'GitLab is down', details: null } })
      .mockResolvedValueOnce(ok(outcome()));
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(await screen.findByText('GitLab is down')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(await screen.findByText('Published 3 comments and your verdict.')).toBeInTheDocument();
  });

  it('closes when asked', async () => {
    const { user, onClose } = open();
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe('when the change request has new commits', () => {
  it('stops before sending, and offers a refresh, since the comments would land on the old lines', async () => {
    const gitReviewSubmitForgeReview = vi.fn();
    open({ linked: linkedFixture({ sync: syncFixture({ headMoved: true }) }), api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    expect(screen.getByRole('alert')).toHaveTextContent('New commits since this round');
    expect(screen.getByRole('button', { name: 'Submit review' })).toBeDisabled();
    expect(gitReviewSubmitForgeReview).not.toHaveBeenCalled();
  });

  it('refreshes the review, then asks the host again', async () => {
    const syncNow = vi.fn().mockResolvedValue(undefined);
    const gitReviewRefresh = vi.fn().mockResolvedValue(ok({ review: reviewFixture({ id: 'r1' }), moved: 1, outdated: 0, fileGone: 0 }));
    const { user } = open({ linked: linkedFixture({ sync: syncFixture({ headMoved: true, syncNow }) }), api: { gitReviewRefresh } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    expect(gitReviewRefresh).toHaveBeenCalledWith('r1');
    await waitFor(() => expect(syncNow).toHaveBeenCalledTimes(1));
  });

  it('stops after the host refused for it, with the host’s words, and asks for the refresh', async () => {
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue({
      ok: false,
      error: 'New commits since this round · Refresh, then submit',
      details: { code: ErrorCode.CONFLICT, message: 'New commits since this round · Refresh, then submit', details: null },
    });
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('button', { name: 'Submit review' }));
    expect(await screen.findByText('Refresh, then submit: comments would land on the old lines.')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Refresh' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Submit review' })).toBeDisabled();
  });
});

describe('where it cannot be used', () => {
  it('is not drawn before the host has said what it allows, or outside a linked review', () => {
    const { unmount } = open({ linked: linkedFixture({ capabilities: null }) });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    unmount();
    open({ linked: null });
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });
});

describe('what the submit says it will send', () => {
  it('names the comments, the files they are on and the verdict, and follows the verdict as it changes', async () => {
    const { user } = open();
    await screen.findByText('3 comments will be published');
    expect(screen.getByText('3 comments on 3 files · Comment')).toBeInTheDocument();
    await user.click(screen.getByRole('radio', { name: 'Approve' }));
    expect(screen.getByText('3 comments on 3 files · Approve')).toBeInTheDocument();
  });

  it('says what a review with no comments is, by its verdict alone', async () => {
    const { user } = open({}, []);
    await screen.findByText('No comments are waiting. The review will carry only its summary and verdict.');
    await user.click(screen.getByRole('radio', { name: 'Approve' }));
    expect(screen.getByText('No comments · Approve')).toBeInTheDocument();
  });

  it('says what each verdict means, under the picker, without changing the names of the choices', async () => {
    const { user } = open();
    await screen.findByText('3 comments will be published');
    expect(screen.getByText('Feedback only: it neither approves nor blocks.')).toBeInTheDocument();
    await user.click(screen.getByRole('radio', { name: 'Approve' }));
    expect(screen.getByText('Say this is good to go.')).toBeInTheDocument();
    await user.click(screen.getByRole('radio', { name: 'Request changes' }));
    expect(screen.getByText('Ask for changes before it goes on.')).toBeInTheDocument();
  });

  it('sends on ⌘↵ from anywhere in the dialog', async () => {
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue(ok(outcome()));
    const { user } = open({ api: { gitReviewSubmitForgeReview } });
    await screen.findByText('3 comments will be published');
    await user.click(screen.getByRole('textbox', { name: 'Summary' }));
    await user.keyboard('{Meta>}{Enter}{/Meta}');
    expect(gitReviewSubmitForgeReview).toHaveBeenCalledTimes(1);
    expect(await screen.findByText('Published 3 comments and your verdict.')).toBeInTheDocument();
  });

  it('does not send on ⌘↵ while there is nothing to send', async () => {
    const gitReviewSubmitForgeReview = vi.fn().mockResolvedValue(ok(outcome()));
    const { user } = open({ api: { gitReviewSubmitForgeReview } }, []);
    await screen.findByText('No comments are waiting. The review will carry only its summary and verdict.');
    await user.click(screen.getByRole('textbox', { name: 'Summary' }));
    await user.keyboard('{Meta>}{Enter}{/Meta}');
    expect(gitReviewSubmitForgeReview).not.toHaveBeenCalled();
  });
});
