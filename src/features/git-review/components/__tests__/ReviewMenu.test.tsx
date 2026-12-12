import { useState } from 'react';

import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import type * as Wire from '@/lib/bindings';
import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { fileEdit, fileOnDisk, resetFileEdit, typedInto } from '../../__tests__/fileEditMock';
import { failed, ok, refFixture, repositoryFixture, reviewFixture, ROOT, settingsFixture } from '../../__tests__/fixtures';
import { ReviewChatActionsContext, type ReviewChatActions } from '../../hooks/useReviewChatActions';
import { ReviewMenu, ReviewMenuDialogs, type ReviewDialog } from '../ReviewMenu';

vi.mock('@/features/file-edit', async () => (await import('../../__tests__/fileEditMock')).fileEditModule());

/** The menu with its dialogs, kept where the toolbar keeps them. */
function Harness({ review, onDeleted }: { review: Wire.GitReviewDto; onDeleted: () => void }) {
  const [dialog, setDialog] = useState<ReviewDialog | null>(null);
  return (
    <>
      <ReviewMenu review={review} onOpen={setDialog} />
      <ReviewMenuDialogs review={review} dialog={dialog} onClose={() => setDialog(null)} onDeleted={onDeleted} />
    </>
  );
}

function chatActions(overrides: Partial<ReviewChatActions> = {}): ReviewChatActions {
  return { sendToChat: vi.fn().mockResolvedValue(undefined), reviewWithAi: vi.fn(), askChat: vi.fn(), busy: false, ...overrides };
}

function renderMenu(review = reviewFixture(), api: Parameters<typeof renderWithApi>[1] = {}, chat: ReviewChatActions | null = null) {
  const onDeleted = vi.fn();
  renderWithApi(
    <TooltipProvider delayDuration={0}>
      <ReviewChatActionsContext.Provider value={chat}>
        <Harness review={review} onDeleted={onDeleted} />
      </ReviewChatActionsContext.Provider>
    </TooltipProvider>,
    {
      gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settingsFixture())),
      gitReviewOpenRepository: vi.fn().mockResolvedValue(ok(repositoryFixture())),
      gitReviewListRefs: vi.fn().mockResolvedValue(ok([])),
      ...api,
    },
  );
  return { onDeleted, user: userEvent.setup() };
}

const open = async (user: ReturnType<typeof userEvent.setup>, item: string) => {
  await user.click(screen.getByRole('button', { name: 'More' }));
  await user.click(await screen.findByRole('menuitem', { name: item }));
};

const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

beforeEach(() => {
  useToastStore.setState({ toasts: [] });
  resetFileEdit();
});

describe('the review\'s menu', () => {
  it('offers what can be done to the review as a whole', async () => {
    const { user } = renderMenu();
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect((await screen.findAllByRole('menuitem')).map((item) => item.textContent)).toEqual([
      'Export as Markdown…',
      'Rename…',
      'Mark done',
      'Repository settings…',
      'Delete…',
    ]);
  });

  it('offers to reopen a review that is done', async () => {
    const { user } = renderMenu(reviewFixture({ state: 'done' }));
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(await screen.findByRole('menuitem', { name: 'Reopen' })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Mark done' })).not.toBeInTheDocument();
  });

  it('has no repository settings for a review with no repository', async () => {
    const { user } = renderMenu(reviewFixture({ root: null }));
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(await screen.findByRole('menuitem', { name: 'Rename…' })).toBeInTheDocument();
    expect(screen.queryByRole('menuitem', { name: 'Repository settings…' })).not.toBeInTheDocument();
  });
});

describe('handing the comments on', () => {
  it('sends the unsent comments to the chat, and says how many', async () => {
    const chat = chatActions();
    const { user } = renderMenu(reviewFixture({ unsentComments: 3 }), {}, chat);
    await open(user, 'Send 3 comments to chat');
    expect(chat.sendToChat).toHaveBeenCalledWith('unsent');
  });

  it('says one comment in the singular', async () => {
    const { user } = renderMenu(reviewFixture({ unsentComments: 1 }), {}, chatActions());
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(await screen.findByRole('menuitem', { name: 'Send 1 comment to chat' })).toBeEnabled();
  });

  it('has nothing to send when every comment has gone', async () => {
    const chat = chatActions();
    const { user } = renderMenu(reviewFixture({ unsentComments: 0 }), {}, chat);
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(await screen.findByRole('menuitem', { name: 'Send to chat' })).toBeDisabled();
    expect(chat.sendToChat).not.toHaveBeenCalled();
  });

  it('waits while the last text is still being composed', async () => {
    const { user } = renderMenu(reviewFixture({ unsentComments: 2 }), {}, chatActions({ busy: true }));
    await user.click(screen.getByRole('button', { name: 'More' }));
    expect(await screen.findByRole('menuitem', { name: 'Send 2 comments to chat' })).toBeDisabled();
  });

  it('offers no sending where there is no chat to send to', async () => {
    const { user } = renderMenu(reviewFixture({ unsentComments: 3 }));
    await user.click(screen.getByRole('button', { name: 'More' }));
    await screen.findAllByRole('menuitem');
    expect(screen.queryByRole('menuitem', { name: /to chat/ })).not.toBeInTheDocument();
  });

  it('opens the export, with the comments not sent yet chosen', async () => {
    const { user } = renderMenu(reviewFixture({ unsentComments: 3 }));
    await open(user, 'Export as Markdown…');
    expect(await screen.findByRole('dialog', { name: 'Export as Markdown' })).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: /Comments not sent yet/ })).toBeChecked();
  });
});

describe('renaming', () => {
  it('saves a new name', async () => {
    const gitReviewRename = vi.fn().mockResolvedValue(ok(null));
    const { user } = renderMenu(reviewFixture(), { gitReviewRename });
    await open(user, 'Rename…');
    const dialog = await screen.findByRole('dialog', { name: 'Rename review' });
    const name = within(dialog).getByRole('textbox', { name: 'Name' });
    expect(name).toHaveValue('Uncommitted changes');
    expect(within(dialog).getByRole('button', { name: 'Rename' })).toBeDisabled();
    await user.clear(name);
    await user.type(name, '  Agent run 3 ');
    await user.click(within(dialog).getByRole('button', { name: 'Rename' }));
    expect(gitReviewRename).toHaveBeenCalledWith('r1', 'Agent run 3');
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });

  it('stays open and says why when the name is refused', async () => {
    const { user } = renderMenu(reviewFixture(), { gitReviewRename: vi.fn().mockResolvedValue(failed('That name is too long.')) });
    await open(user, 'Rename…');
    const dialog = await screen.findByRole('dialog', { name: 'Rename review' });
    await user.type(within(dialog).getByRole('textbox', { name: 'Name' }), '!');
    await user.click(within(dialog).getByRole('button', { name: 'Rename' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't rename the review", message: 'That name is too long.' }]));
    expect(screen.getByRole('dialog', { name: 'Rename review' })).toBeInTheDocument();
  });
});

describe('finishing and reopening', () => {
  it('marks the review done', async () => {
    const gitReviewSetState = vi.fn().mockResolvedValue(ok(null));
    const { user } = renderMenu(reviewFixture(), { gitReviewSetState });
    await open(user, 'Mark done');
    await waitFor(() => expect(gitReviewSetState).toHaveBeenCalledWith('r1', 'done'));
  });

  it('reopens it', async () => {
    const gitReviewSetState = vi.fn().mockResolvedValue(ok(null));
    const { user } = renderMenu(reviewFixture({ state: 'done' }), { gitReviewSetState });
    await open(user, 'Reopen');
    await waitFor(() => expect(gitReviewSetState).toHaveBeenCalledWith('r1', 'open'));
  });

  it('says why it could not', async () => {
    const { user } = renderMenu(reviewFixture(), { gitReviewSetState: vi.fn().mockResolvedValue(failed('The database is locked.')) });
    await open(user, 'Mark done');
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't mark the review done", message: 'The database is locked.' }]));
  });
});

describe('deleting', () => {
  it('says what goes and what stays, and keeps the conversations unless asked', async () => {
    const gitReviewDelete = vi.fn().mockResolvedValue(ok(null));
    const { user, onDeleted } = renderMenu(reviewFixture({ title: 'Agent run 3' }), { gitReviewDelete });
    await open(user, 'Delete…');
    const dialog = await screen.findByRole('dialog', { name: 'Delete “Agent run 3”?' });
    expect(dialog).toHaveTextContent("The repository isn't touched.");
    const checkbox = within(dialog).getByRole('checkbox', { name: 'Also delete its conversations' });
    expect(checkbox).not.toBeChecked();
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }));
    expect(gitReviewDelete).toHaveBeenCalledWith('r1', false);
    await waitFor(() => expect(onDeleted).toHaveBeenCalledOnce());
  });

  it('deletes the conversations too when ticked', async () => {
    const gitReviewDelete = vi.fn().mockResolvedValue(ok(null));
    const { user } = renderMenu(reviewFixture(), { gitReviewDelete });
    await open(user, 'Delete…');
    const dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('checkbox', { name: 'Also delete its conversations' }));
    await user.click(within(dialog).getByRole('button', { name: 'Delete' }));
    await waitFor(() => expect(gitReviewDelete).toHaveBeenCalledWith('r1', true));
  });

  it('can be cancelled, and leaves the review as it was', async () => {
    const gitReviewDelete = vi.fn();
    const { user, onDeleted } = renderMenu(reviewFixture(), { gitReviewDelete });
    await open(user, 'Delete…');
    await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Cancel' }));
    expect(gitReviewDelete).not.toHaveBeenCalled();
    expect(onDeleted).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });

  describe('with edits that are not saved', () => {
    beforeEach(() => {
      fileOnDisk(ROOT, 'src/a.rs', 'one\n');
      typedInto(ROOT, 'src/a.rs', 'two\n');
    });

    it('asks about them first, and deletes once the person has dealt with them', async () => {
      const gitReviewDelete = vi.fn().mockResolvedValue(ok(null));
      const { user, onDeleted } = renderMenu(reviewFixture(), { gitReviewDelete });
      await open(user, 'Delete…');
      await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Delete' }));

      await waitFor(() => expect(onDeleted).toHaveBeenCalledOnce());
      expect(fileEdit.guards).toEqual([{ root: ROOT, paths: ['src/a.rs'] }]);
      expect(gitReviewDelete).toHaveBeenCalledWith('r1', false);
    });

    it('keeps the review when the person chooses to stay', async () => {
      fileEdit.guardAnswer = false;
      const gitReviewDelete = vi.fn();
      const { user, onDeleted } = renderMenu(reviewFixture(), { gitReviewDelete });
      await open(user, 'Delete…');
      await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Delete' }));

      await waitFor(() => expect(fileEdit.guards).toHaveLength(1));
      expect(gitReviewDelete).not.toHaveBeenCalled();
      expect(onDeleted).not.toHaveBeenCalled();
      expect(screen.getByRole('dialog')).toBeInTheDocument();
    });
  });

  it('stays open and says why when it could not', async () => {
    const { user, onDeleted } = renderMenu(reviewFixture(), { gitReviewDelete: vi.fn().mockResolvedValue(failed('The database is locked.')) });
    await open(user, 'Delete…');
    await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Delete' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't delete the review", message: 'The database is locked.' }]));
    expect(onDeleted).not.toHaveBeenCalled();
    expect(screen.getByRole('dialog')).toBeInTheDocument();
  });
});

describe('the repository\'s settings', () => {
  it('saves a default base and generated-file patterns, keeping the preset last applied', async () => {
    const settings = settingsFixture({ lastPresetId: 'p1' });
    const gitReviewSetRepositorySettings = vi.fn().mockImplementation((saved) => Promise.resolve(ok(saved)));
    const { user } = renderMenu(reviewFixture(), {
      gitReviewRepositorySettings: vi.fn().mockResolvedValue(ok(settings)),
      gitReviewSetRepositorySettings,
      gitReviewListRefs: vi.fn().mockResolvedValue(ok([refFixture('develop')])),
    });
    await open(user, 'Repository settings…');
    const dialog = await screen.findByRole('dialog', { name: 'lattice settings' });
    const save = await within(dialog).findByRole('button', { name: 'Save' });
    expect(save).toBeDisabled();

    await user.type(within(dialog).getByRole('textbox', { name: 'Generated files' }), 'src/lib/bindings.ts{Enter}crates/**/.sqlx/**');
    await waitFor(() => expect(within(dialog).getByRole('combobox', { name: 'Default base' })).toBeEnabled());
    await user.click(within(dialog).getByRole('combobox', { name: 'Default base' }));
    await user.click(await screen.findByRole('option', { name: /^develop/ }));
    await user.click(save);
    await waitFor(() =>
      expect(gitReviewSetRepositorySettings).toHaveBeenCalledWith({
        ...settings,
        defaultBase: 'develop',
        generatedGlobs: ['src/lib/bindings.ts', 'crates/**/.sqlx/**'],
      }),
    );
    await waitFor(() => expect(screen.queryByRole('dialog')).not.toBeInTheDocument());
  });

  it('says why a setting was refused, and stays open', async () => {
    const { user } = renderMenu(reviewFixture(), {
      gitReviewSetRepositorySettings: vi.fn().mockResolvedValue(failed('"nope" isn\'t a branch or revision in this repository.')),
    });
    await open(user, 'Repository settings…');
    const dialog = await screen.findByRole('dialog', { name: 'lattice settings' });
    await user.type(await within(dialog).findByRole('textbox', { name: 'Generated files' }), 'a');
    await user.click(within(dialog).getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(toasts()[0]?.title).toBe("Couldn't save the repository's settings"));
    expect(screen.getByRole('dialog', { name: 'lattice settings' })).toBeInTheDocument();
  });

  it('says when the settings cannot be read', async () => {
    const { user } = renderMenu(reviewFixture(), { gitReviewRepositorySettings: vi.fn().mockResolvedValue(failed('The database is locked.')) });
    await open(user, 'Repository settings…');
    expect(await screen.findByRole('alert')).toHaveTextContent("The settings couldn't be loaded: The database is locked.");
  });
});
