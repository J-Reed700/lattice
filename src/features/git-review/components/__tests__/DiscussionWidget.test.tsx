import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import type * as Wire from '@/lib/bindings';
import { readDraft, setDraft } from '@/shared/drafts/drafts';
import { renderWithApi } from '@/tests/renderWithApi';

import { commentFixture, discussionFixture, draftFixture } from '../../__tests__/discussionFixtures';
import { fileEdit, resetFileEdit } from '../../__tests__/fileEditMock';
import { explorerFileFixture, ok, ROOT } from '../../__tests__/fixtures';
import { DiscussionWidget, replyDraftKey, type DiscussionWidgetProps } from '../DiscussionWidget';

vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());
vi.mock('@/components/TiptapEditor', () => ({
  TiptapViewer: ({ content }: { content: string }) => <div data-testid="markdown">{content}</div>,
}));

type Api = Parameters<typeof renderWithApi>[1];

function widget(over: Partial<DiscussionWidgetProps> = {}, api: Api = {}) {
  const props: DiscussionWidgetProps = {
    discussion: discussionFixture(),
    reviewId: 'r1',
    folded: false,
    focused: false,
    onToggleFold: vi.fn(),
    onFocusDiscussion: vi.fn(),
    ...over,
  };
  const user = userEvent.setup();
  const view = renderWithApi(
    <TooltipProvider delayDuration={0}>
      <DiscussionWidget {...props} />
    </TooltipProvider>,
    api,
  );
  return { props, user, ...view };
}

const article = (name: string | RegExp = /^Discussion on/) => screen.getByRole('article', { name });

beforeEach(() => {
  setDraft(replyDraftKey('d1'), '');
  resetFileEdit();
});

describe('an open discussion', () => {
  it('names where it is and that it is open, and shows each comment: who, what kind, when, and its words', () => {
    widget();
    expect(article('Discussion on lines 4–5 (head), open')).toBeInTheDocument();
    expect(screen.getByText('You')).toBeInTheDocument();
    // The kind is on the discussion's header and on the comment itself.
    const comment = document.querySelector<HTMLElement>('[data-comment="c1"]');
    expect(comment).not.toBeNull();
    expect(within(comment!).getByText('Comment', { selector: 'span' })).toBeInTheDocument();
    expect(screen.getByTestId('markdown')).toHaveTextContent('Why not a `Vec` here?');
    expect(screen.getByRole('button', { name: 'Resolve' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Reply' })).toBeInTheDocument();
  });

  it('shows a suggestion under the words that go with it, and says an empty one asks for the lines to go', () => {
    const { unmount } = widget({
      discussion: discussionFixture({ comments: [commentFixture({ suggestion: 'let a = 2;' })] }),
    });
    expect(screen.getByText('Suggested change')).toBeInTheDocument();
    expect(screen.getByText('let a = 2;')).toBeInTheDocument();
    unmount();
    widget({ discussion: discussionFixture({ comments: [commentFixture({ suggestion: '' })] }) });
    expect(screen.getByText('Remove these lines.')).toBeInTheDocument();
  });

  it('lists the comments in the order they were written', () => {
    widget({
      discussion: discussionFixture({
        comments: [commentFixture({ id: 'c1', body: 'First' }), commentFixture({ id: 'c2', body: 'Second', author: 'assistant' })],
      }),
    });
    expect(screen.getAllByTestId('markdown').map((node) => node.textContent)).toEqual(['First', 'Second']);
    expect(screen.getByText('Assistant')).toBeInTheDocument();
  });

  it('tells the page it was worked in, by a press or by focus', () => {
    const { props } = widget();
    fireEvent.pointerDown(article());
    expect(props.onFocusDiscussion).toHaveBeenCalledTimes(1);
    article().focus();
    expect(props.onFocusDiscussion).toHaveBeenCalledTimes(2);
  });
});

describe('folding', () => {
  it('shows one line: the first comment’s words and how many there are, with no reply', () => {
    widget({
      folded: true,
      discussion: discussionFixture({ comments: [commentFixture({ body: 'Why not a Vec?\nMore detail' }), commentFixture({ id: 'c2' })] }),
    });
    expect(screen.getByText('Why not a Vec? · 2 comments')).toBeInTheDocument();
    expect(screen.queryByTestId('markdown')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Reply' })).toBeNull();
  });

  it('is asked to fold or unfold by the chevron, whose name says which', async () => {
    const { props, user, unmount } = widget();
    await user.click(screen.getByRole('button', { name: 'Fold the discussion on lines 4–5 (head)' }));
    expect(props.onToggleFold).toHaveBeenCalledTimes(1);
    unmount();
    const folded = widget({ folded: true });
    const button = screen.getByRole('button', { name: 'Show the discussion on lines 4–5 (head)' });
    expect(button).toHaveAttribute('aria-expanded', 'false');
    await folded.user.click(button);
    expect(folded.props.onToggleFold).toHaveBeenCalledTimes(1);
  });
});

describe('resolving', () => {
  it('Resolve resolves it', async () => {
    const gitReviewSetDiscussionState = vi.fn().mockResolvedValue(ok(discussionFixture({ state: 'resolved' })));
    const { user } = widget({}, { gitReviewSetDiscussionState });
    await user.click(screen.getByRole('button', { name: 'Resolve' }));
    expect(gitReviewSetDiscussionState).toHaveBeenCalledWith('d1', 'resolved');
  });

  it('a resolved one says so, and Reopen opens it again', async () => {
    const gitReviewSetDiscussionState = vi.fn().mockResolvedValue(ok(discussionFixture()));
    const { user } = widget({ discussion: discussionFixture({ state: 'resolved' }) }, { gitReviewSetDiscussionState });
    expect(article('Discussion on lines 4–5 (head), resolved')).toBeInTheDocument();
    expect(screen.getByText('Resolved')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Reopen' }));
    expect(gitReviewSetDiscussionState).toHaveBeenCalledWith('d1', 'open');
  });
});

describe('replying', () => {
  it('opens a composer, and posts the reply in this discussion', async () => {
    const gitReviewAddComment = vi.fn().mockResolvedValue(ok(discussionFixture()));
    const { user } = widget({}, { gitReviewAddComment });
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await user.click(screen.getByRole('button', { name: 'Question' }));
    await user.type(screen.getByRole('textbox', { name: 'Reply' }), 'Because it is hot.');
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    expect(gitReviewAddComment).toHaveBeenCalledWith('d1', 'question', 'Because it is hot.', null);
    await waitFor(() => expect(screen.queryByRole('textbox', { name: 'Reply' })).toBeNull());
    expect(readDraft(replyDraftKey('d1'))).toBe('');
  });

  it('starts from the lines the discussion quotes when the reply suggests a change', async () => {
    const { user } = widget();
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await user.click(screen.getByRole('button', { name: 'Suggest a change' }));
    expect(screen.getByRole('textbox', { name: 'Suggested replacement for the lines' })).toHaveValue('let a = 2;\n}');
  });

  it('shows the refusal and keeps the words', async () => {
    const gitReviewAddComment = vi.fn().mockResolvedValue({ ok: false, error: 'That discussion is gone.' });
    const { user } = widget({}, { gitReviewAddComment });
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await user.type(screen.getByRole('textbox', { name: 'Reply' }), 'hello');
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('That discussion is gone.');
    expect(screen.getByRole('textbox', { name: 'Reply' })).toHaveValue('hello');
  });

  it('cancelling throws unsent words away, after asking', async () => {
    const { user } = widget();
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    await user.type(screen.getByRole('textbox', { name: 'Reply' }), 'never mind');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await user.click(screen.getByRole('button', { name: 'Discard' }));
    expect(screen.getByRole('button', { name: 'Reply' })).toBeInTheDocument();
    expect(readDraft(replyDraftKey('d1'))).toBe('');
  });

  it('finds a reply begun before it was scrolled away already open, with its words', () => {
    setDraft(replyDraftKey('d1'), 'unfinished');
    widget();
    expect(screen.getByRole('textbox', { name: 'Reply' })).toHaveValue('unfinished');
  });
});

describe('a comment of the reader’s own', () => {
  it('can be edited: the composer starts from its words, and the change is sent', async () => {
    const gitReviewEditComment = vi.fn().mockResolvedValue(ok(discussionFixture()));
    const { user } = widget({}, { gitReviewEditComment });
    await user.click(screen.getByRole('button', { name: 'Edit comment' }));
    const field = screen.getByRole('textbox', { name: 'Edit comment' });
    expect(field).toHaveValue('Why not a `Vec` here?');
    await user.clear(field);
    await user.type(field, 'Use a Vec.');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(gitReviewEditComment).toHaveBeenCalledWith('c1', { kind: 'comment', body: 'Use a Vec.', suggestion: { action: 'keep' } });
    await waitFor(() => expect(screen.queryByRole('textbox', { name: 'Edit comment' })).toBeNull());
  });

  describe('with a suggestion, an edit', () => {
    const suggesting = () => discussionFixture({ comments: [commentFixture({ suggestion: 'let a = 2;' })] });
    const saved = async (change: (user: ReturnType<typeof userEvent.setup>) => Promise<void>) => {
      const gitReviewEditComment = vi.fn().mockResolvedValue(ok(suggesting()));
      const { user } = widget({ discussion: suggesting() }, { gitReviewEditComment });
      await user.click(screen.getByRole('button', { name: 'Edit comment' }));
      await change(user);
      await user.click(screen.getByRole('button', { name: 'Save' }));
      return gitReviewEditComment;
    };

    it('leaves the suggestion when it was not touched', async () => {
      const gitReviewEditComment = await saved(async () => undefined);
      expect(gitReviewEditComment).toHaveBeenCalledWith('c1', { kind: 'comment', body: 'Why not a `Vec` here?', suggestion: { action: 'keep' } });
    });

    it('replaces it with the text the reader wrote', async () => {
      const gitReviewEditComment = await saved(async (user) => {
        await user.type(screen.getByRole('textbox', { name: 'Suggested replacement for the lines' }), ' // two');
      });
      expect(gitReviewEditComment).toHaveBeenCalledWith('c1', {
        kind: 'comment',
        body: 'Why not a `Vec` here?',
        suggestion: { action: 'replace', text: 'let a = 2; // two' },
      });
    });

    it('takes it away when the reader does', async () => {
      const gitReviewEditComment = await saved(async (user) => {
        await user.click(screen.getByRole('button', { name: 'Remove the suggestion' }));
      });
      expect(gitReviewEditComment).toHaveBeenCalledWith('c1', { kind: 'comment', body: 'Why not a `Vec` here?', suggestion: { action: 'remove' } });
    });

    it('replaces it with nothing, which asks for the lines to go, when the reader empties it', async () => {
      const gitReviewEditComment = await saved(async (user) => {
        await user.clear(screen.getByRole('textbox', { name: 'Suggested replacement for the lines' }));
      });
      expect(gitReviewEditComment).toHaveBeenCalledWith('c1', {
        kind: 'comment',
        body: 'Why not a `Vec` here?',
        suggestion: { action: 'replace', text: '' },
      });
    });
  });

  it('can be deleted, after asking', async () => {
    const gitReviewDeleteComment = vi.fn().mockResolvedValue(ok(null));
    const { user } = widget({}, { gitReviewDeleteComment });
    await user.click(screen.getByRole('button', { name: 'Delete comment' }));
    expect(screen.getByRole('alertdialog', { name: 'Delete this comment?' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Keep it' }));
    expect(gitReviewDeleteComment).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Delete comment' }));
    await user.click(screen.getByRole('button', { name: 'Delete' }));
    expect(gitReviewDeleteComment).toHaveBeenCalledWith('c1');
  });

  it('is changed by nobody on the code host’s behalf: its own comments carry no edit or delete', () => {
    widget({ discussion: discussionFixture({ comments: [commentFixture({ author: 'forge' as never })] }) });
    expect(screen.getByText('Code host')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Edit comment' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Delete comment' })).toBeNull();
  });
});

describe('the model’s drafts', () => {
  const drafted = () => discussionFixture({ comments: [commentFixture(), draftFixture()] });

  it('are drawn apart, as drafts from chat, with Accept, Edit and Dismiss', () => {
    widget({ discussion: drafted() });
    expect(article('Discussion on lines 4–5 (head), draft')).toBeInTheDocument();
    expect(screen.getByText('Draft · from chat')).toBeInTheDocument();
    expect(screen.getByText('This could overflow.')).toBeInTheDocument();
    for (const name of ['Accept', 'Edit', 'Dismiss']) expect(screen.getByRole('button', { name })).toBeInTheDocument();
    // The reader's own comment is not a draft.
    expect(screen.getAllByText('Draft · from chat')).toHaveLength(1);
  });

  it('Accept makes the draft the reader’s comment', async () => {
    const gitReviewAcceptDrafts = vi.fn().mockResolvedValue(ok(null));
    const { user } = widget({ discussion: drafted() }, { gitReviewAcceptDrafts });
    await user.click(screen.getByRole('button', { name: 'Accept' }));
    expect(gitReviewAcceptDrafts).toHaveBeenCalledWith(['c-draft']);
  });

  it('Dismiss throws the draft away', async () => {
    const gitReviewDismissDrafts = vi.fn().mockResolvedValue(ok(null));
    const { user } = widget({ discussion: drafted() }, { gitReviewDismissDrafts });
    await user.click(screen.getByRole('button', { name: 'Dismiss' }));
    expect(gitReviewDismissDrafts).toHaveBeenCalledWith(['c-draft']);
  });

  it('Edit changes the draft’s words, which stay a draft until accepted', async () => {
    const gitReviewEditComment = vi.fn().mockResolvedValue(ok(drafted()));
    const { user } = widget({ discussion: drafted() }, { gitReviewEditComment });
    await user.click(screen.getByRole('button', { name: 'Edit' }));
    const field = screen.getByRole('textbox', { name: 'Edit the draft' });
    expect(field).toHaveValue('This could overflow.');
    await user.type(field, ' Use checked_add.');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(gitReviewEditComment).toHaveBeenCalledWith('c-draft', {
      kind: 'comment',
      body: 'This could overflow. Use checked_add.',
      suggestion: { action: 'keep' },
    });
  });
});

describe('an outdated discussion', () => {
  it('quotes the lines it was written on, which the code no longer shows, and can still be replied to', () => {
    widget({ discussion: discussionFixture({ anchorStatus: 'outdated', quoted: ['old line one', 'old line two'] }) });
    expect(screen.getByText('The lines this was written on have changed since.')).toBeInTheDocument();
    expect(screen.getByLabelText('The lines it was written on')).toHaveTextContent(/old line one\s+old line two/);
    expect(screen.getByRole('button', { name: 'Reply' })).toBeInTheDocument();
  });

  it('quotes the lines of a discussion whose file is not in the round, and says that is why', () => {
    widget({ discussion: discussionFixture({ anchorStatus: 'file_gone', quoted: ['fn gone() {}'] }) });
    expect(screen.getByText('The file this was written on is not in this round.')).toBeInTheDocument();
    expect(screen.getByLabelText('The lines it was written on')).toHaveTextContent('fn gone() {}');
    expect(screen.queryByText('The lines this was written on have changed since.')).toBeNull();
  });

  it('says nothing of it for a discussion still on its lines', () => {
    widget();
    expect(screen.queryByText('The lines this was written on have changed since.')).toBeNull();
  });
});

describe('focus', () => {
  it('goes to the discussion when a key walked to it', () => {
    const { rerender, props } = widget();
    expect(article()).not.toHaveFocus();
    rerender(
      <TooltipProvider>
        <DiscussionWidget {...props} focused />
      </TooltipProvider>,
    );
    expect(article()).toHaveFocus();
  });

  it('stays where the reader is already typing in it', async () => {
    const { user, rerender, props } = widget();
    await user.click(screen.getByRole('button', { name: 'Reply' }));
    const field = screen.getByRole('textbox', { name: 'Reply' });
    expect(field).toHaveFocus();
    rerender(
      <TooltipProvider>
        <DiscussionWidget {...props} focused />
      </TooltipProvider>,
    );
    expect(field).toHaveFocus();
  });
});

describe('Apply on a suggestion', () => {
  const FILE = 'a\nb\nc\nlet a = 2;\n}\n';
  const suggesting = (over: Partial<Wire.DiscussionDto> = {}) =>
    discussionFixture({ comments: [commentFixture({ suggestion: 'let a = 3;\n}' })], ...over });
  const apply = () => screen.queryByRole('button', { name: 'Apply' });

  it('is not there unless the page says the suggestion can be put in a file', () => {
    widget({ discussion: suggesting() });
    expect(apply()).toBeNull();
    expect(screen.getByText('Suggested change')).toBeInTheDocument();
  });

  it('is under a suggestion the page says can, and not under a comment with none', () => {
    const { unmount } = widget({ discussion: suggesting(), applyRoot: ROOT });
    expect(apply()).toBeInTheDocument();
    unmount();
    widget({ applyRoot: ROOT });
    expect(apply()).toBeNull();
  });

  it('is not on lines of the old version, lines that changed since, a file that left, or the code host’s threads', () => {
    for (const over of [
      { anchor: { ...suggesting().anchor, side: 'base' as const } },
      { anchorStatus: 'outdated' as const },
      { anchorStatus: 'file_gone' as const },
      { origin: 'forge' as const },
    ]) {
      const { unmount } = widget({ discussion: suggesting(over), applyRoot: ROOT });
      expect(apply(), JSON.stringify(over)).toBeNull();
      unmount();
    }
  });

  it('puts the suggestion in the file on disk, in place of the lines it is on', async () => {
    const explorerReadFile = vi.fn().mockResolvedValue(ok(explorerFileFixture(FILE)));
    const { user } = widget({ discussion: suggesting(), applyRoot: ROOT }, { explorerReadFile });
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    await waitFor(() =>
      expect(fileEdit.saves).toEqual([{ root: ROOT, path: 'src/a.rs', text: 'a\nb\nc\nlet a = 3;\n}\n', from: 'fp-0' }]),
    );
  });

  it('is under the model’s draft too, which Apply accepts once the suggestion is in the file', async () => {
    const gitReviewAcceptDrafts = vi.fn().mockResolvedValue(ok(null));
    const explorerReadFile = vi.fn().mockResolvedValue(ok(explorerFileFixture(FILE)));
    const drafted = discussionFixture({ comments: [draftFixture({ suggestion: 'let a = 3;\n}' })] });
    const { user } = widget({ discussion: drafted, applyRoot: ROOT }, { gitReviewAcceptDrafts, explorerReadFile });
    expect(screen.getByRole('button', { name: 'Accept' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    await waitFor(() => expect(gitReviewAcceptDrafts).toHaveBeenCalledWith(['c-draft']));
    expect(fileEdit.saves).toHaveLength(1);
  });

  it('is not under a draft that suggests nothing', () => {
    widget({ discussion: discussionFixture({ comments: [draftFixture()] }), applyRoot: ROOT });
    expect(apply()).toBeNull();
  });
});
