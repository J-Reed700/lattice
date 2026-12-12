import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { failed, ok, reviewFixture } from '../../__tests__/fixtures';
import { ReviewExportDialog } from '../ReviewExportDialog';

const mocks = vi.hoisted(() => ({ saveTextFile: vi.fn() }));
vi.mock('../../hooks/saveTextFile', () => ({ saveTextFile: mocks.saveTextFile }));

const MARKDOWN = '# Fix the parser\n\nComparing main…feat\n\n## src/a.rs\n- must fix\n';
const toasts = () => useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }));

let writeText: ReturnType<typeof vi.fn>;

function show(review = reviewFixture({ title: 'Fix the parser', unsentComments: 3 }), api: Parameters<typeof renderWithApi>[1] = {}) {
  const onClose = vi.fn();
  const gitReviewExportMarkdown = vi.fn().mockResolvedValue(ok(MARKDOWN));
  renderWithApi(<ReviewExportDialog review={review} onClose={onClose} />, { gitReviewExportMarkdown, ...api });
  const user = userEvent.setup();
  // `setup` puts its own clipboard on the navigator; the test's goes over it.
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
  return { onClose, gitReviewExportMarkdown, user };
}

beforeEach(() => {
  mocks.saveTextFile.mockReset();
  useToastStore.setState({ toasts: [] });
  writeText = vi.fn().mockResolvedValue(undefined);
});
afterEach(() => Reflect.deleteProperty(navigator, 'clipboard'));

describe('exporting the comments as Markdown', () => {
  it('offers the comments not sent yet, with their count, or all of them', () => {
    show();
    expect(screen.getByRole('radio', { name: /Comments not sent yet/ })).toBeChecked();
    expect(screen.getByText('3 comments not sent to a chat yet.')).toBeInTheDocument();
    expect(screen.getByRole('radio', { name: /All comments/ })).not.toBeChecked();
  });

  it('starts on all comments when none are unsent', () => {
    show(reviewFixture({ unsentComments: 0 }));
    expect(screen.getByRole('radio', { name: /All comments/ })).toBeChecked();
  });

  it('copies the Markdown for the scope chosen, says how much, and closes', async () => {
    const { user, gitReviewExportMarkdown, onClose } = show();
    await user.click(screen.getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(gitReviewExportMarkdown).toHaveBeenCalledWith('r1', 'unsent');
    expect(writeText).toHaveBeenCalledWith(MARKDOWN);
    expect(toasts()).toEqual([{ title: 'Copied as Markdown', message: '7 lines on the clipboard.' }]);
  });

  it('exports all comments when that is chosen', async () => {
    const { user, gitReviewExportMarkdown } = show();
    await user.click(screen.getByRole('radio', { name: /All comments/ }));
    await user.click(screen.getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(gitReviewExportMarkdown).toHaveBeenCalledWith('r1', 'all'));
  });

  it('saves the Markdown as a file named for the review, and closes', async () => {
    const { user, onClose } = show();
    await user.click(screen.getByRole('button', { name: 'Save as file' }));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
    expect(mocks.saveTextFile).toHaveBeenCalledWith('fix-the-parser-comments.md', MARKDOWN);
    expect(writeText).not.toHaveBeenCalled();
    expect(toasts()).toEqual([{ title: 'Saved as Markdown', message: 'fix-the-parser-comments.md' }]);
  });

  it('says what the backend said when it cannot compose the Markdown, and stays open', async () => {
    const { user, onClose } = show(undefined, { gitReviewExportMarkdown: vi.fn().mockResolvedValue(failed('That review is gone.')) });
    await user.click(screen.getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't copy the comments", message: 'That review is gone.' }]));
    expect(onClose).not.toHaveBeenCalled();
    expect(writeText).not.toHaveBeenCalled();
  });

  it('says so when the clipboard refuses, and stays open', async () => {
    writeText.mockRejectedValue(new Error('Clipboard access was denied.'));
    const { user, onClose } = show();
    await user.click(screen.getByRole('button', { name: 'Copy' }));
    await waitFor(() => expect(toasts()).toEqual([{ title: "Couldn't copy the comments", message: 'Clipboard access was denied.' }]));
    expect(onClose).not.toHaveBeenCalled();
  });

  it('is cancelled without exporting anything', async () => {
    const { user, onClose, gitReviewExportMarkdown } = show();
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(gitReviewExportMarkdown).not.toHaveBeenCalled();
  });
});
