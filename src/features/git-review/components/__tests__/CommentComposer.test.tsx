import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { readDraft, setDraft } from '@/shared/drafts/drafts';

import { CommentComposer, type CommentComposerProps } from '../CommentComposer';

function composer(over: Partial<CommentComposerProps> = {}) {
  const props: CommentComposerProps = {
    mode: 'new',
    label: 'Comment',
    onSubmit: vi.fn(),
    onCancel: vi.fn(),
    ...over,
  };
  const user = userEvent.setup();
  const view = render(<CommentComposer {...props} />);
  return { props, user, ...view };
}

const field = () => screen.getByRole('textbox', { name: 'Comment' });

beforeEach(() => {
  setDraft('git-review:test', '');
});

describe('CommentComposer', () => {
  it('opens with the cursor in the field, and nothing to post yet', () => {
    composer();
    expect(field()).toHaveFocus();
    expect(screen.getByRole('button', { name: 'Post' })).toBeDisabled();
  });

  it('offers the five kinds, with Comment picked', () => {
    composer();
    const kinds = screen.getByRole('group', { name: 'Kind' });
    expect(Array.from(kinds.querySelectorAll('button')).map((button) => button.textContent)).toEqual([
      'Comment',
      'Question',
      'Must fix',
      'Nit',
      'Praise',
    ]);
    expect(screen.getByRole('button', { name: 'Comment', pressed: true })).toBeInTheDocument();
  });

  it('posts the kind and the words with the button', async () => {
    const { props, user } = composer();
    await user.click(screen.getByRole('button', { name: 'Must fix' }));
    await user.type(field(), 'This leaks the handle.');
    await user.click(screen.getByRole('button', { name: 'Post' }));
    expect(props.onSubmit).toHaveBeenCalledWith({ kind: 'must_fix', body: 'This leaks the handle.', suggestion: null });
  });

  it('posts with the command key and Enter, whichever key the platform calls it', async () => {
    const { props, user } = composer();
    await user.type(field(), 'Looks right');
    fireEvent.keyDown(field(), { key: 'Enter', metaKey: true });
    fireEvent.keyDown(field(), { key: 'Enter', ctrlKey: true });
    expect(props.onSubmit).toHaveBeenCalledTimes(2);
    expect(props.onSubmit).toHaveBeenLastCalledWith({ kind: 'comment', body: 'Looks right', suggestion: null });
  });

  it('posts and leaves from any control of the form, not only from the text', async () => {
    const { props, user } = composer();
    await user.type(field(), 'Looks right');
    const kind = screen.getByRole('button', { name: 'Nit' });
    fireEvent.keyDown(kind, { key: 'Enter', metaKey: true });
    expect(props.onSubmit).toHaveBeenCalledWith({ kind: 'comment', body: 'Looks right', suggestion: null });
    fireEvent.keyDown(kind, { key: 'Escape' });
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
  });

  it('does not post words that are only space, or while it is posting', async () => {
    const { props, user, rerender } = composer();
    await user.type(field(), '   ');
    fireEvent.keyDown(field(), { key: 'Enter', metaKey: true });
    expect(props.onSubmit).not.toHaveBeenCalled();
    await user.type(field(), 'real words');
    rerender(<CommentComposer {...props} submitting />);
    expect(screen.getByRole('button', { name: 'Posting…' })).toBeDisabled();
    fireEvent.keyDown(field(), { key: 'Enter', metaKey: true });
    expect(props.onSubmit).not.toHaveBeenCalled();
  });

  it('is a reply or an edit by the word on its button', () => {
    const { unmount } = composer({ mode: 'reply', label: 'Reply' });
    expect(screen.getByRole('button', { name: 'Reply' })).toBeInTheDocument();
    unmount();
    composer({ mode: 'edit', label: 'Edit comment', initial: { body: 'Old', kind: 'nit' } });
    expect(screen.getByRole('button', { name: 'Save' })).toBeEnabled();
    expect(screen.getByRole('textbox', { name: 'Edit comment' })).toHaveValue('Old');
    expect(screen.getByRole('button', { name: 'Nit', pressed: true })).toBeInTheDocument();
  });

  it('shows what the backend refused with, and keeps the words', async () => {
    const { user } = composer({ error: 'A comment can’t be longer than 64 KiB.' });
    await user.type(field(), 'words');
    expect(screen.getByRole('alert')).toHaveTextContent('A comment can’t be longer than 64 KiB.');
    expect(field()).toHaveValue('words');
  });
});

describe('suggesting a change', () => {
  it('starts from the lines the comment is on, which can be edited and posted', async () => {
    const { props, user } = composer({ quoted: ['let a = 1;', 'let b = 2;'] });
    await user.type(field(), 'Use one binding');
    await user.click(screen.getByRole('button', { name: 'Suggest a change' }));
    const suggestion = screen.getByRole('textbox', { name: 'Suggested replacement for the lines' });
    expect(suggestion).toHaveValue('let a = 1;\nlet b = 2;');
    await user.clear(suggestion);
    await user.type(suggestion, 'let ab = 3;');
    await user.click(screen.getByRole('button', { name: 'Post' }));
    expect(props.onSubmit).toHaveBeenCalledWith({ kind: 'comment', body: 'Use one binding', suggestion: 'let ab = 3;' });
  });

  it('can be taken away again, and an empty one is kept: it asks for the lines to go', async () => {
    const { props, user } = composer({ quoted: ['x'] });
    await user.type(field(), 'Remove it');
    await user.click(screen.getByRole('button', { name: 'Suggest a change' }));
    await user.click(screen.getByRole('button', { name: 'Remove the suggestion' }));
    expect(screen.queryByRole('textbox', { name: 'Suggested replacement for the lines' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Suggest a change' }));
    await user.clear(screen.getByRole('textbox', { name: 'Suggested replacement for the lines' }));
    await user.click(screen.getByRole('button', { name: 'Post' }));
    expect(props.onSubmit).toHaveBeenCalledWith({ kind: 'comment', body: 'Remove it', suggestion: '' });
  });

  it('is shown by an edit of a comment that has one, which can leave it, change it or take it away', async () => {
    const { props, user } = composer({ mode: 'edit', label: 'Edit comment', initial: { body: 'Old', suggestion: 'new code' } });
    const suggestion = screen.getByRole('textbox', { name: 'Suggested replacement for the lines' });
    expect(suggestion).toHaveValue('new code');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(props.onSubmit).toHaveBeenLastCalledWith({ kind: 'comment', body: 'Old', suggestion: 'new code' });
    await user.type(suggestion, '!');
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(props.onSubmit).toHaveBeenLastCalledWith({ kind: 'comment', body: 'Old', suggestion: 'new code!' });
    await user.click(screen.getByRole('button', { name: 'Remove the suggestion' }));
    expect(screen.queryByRole('textbox', { name: 'Suggested replacement for the lines' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Save' }));
    expect(props.onSubmit).toHaveBeenLastCalledWith({ kind: 'comment', body: 'Old', suggestion: null });
  });

  it('counts taking a suggestion away as a change, which leaving asks about', async () => {
    const { props, user } = composer({ mode: 'edit', label: 'Edit comment', initial: { body: 'Old', suggestion: 'new code' } });
    await user.click(screen.getByRole('button', { name: 'Remove the suggestion' }));
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Edit comment' }), { key: 'Escape' });
    expect(props.onCancel).not.toHaveBeenCalled();
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
  });
});

describe('leaving', () => {
  it('asks first when only the suggestion was written over, and not for one still as it was offered', async () => {
    const { props, user } = composer({ quoted: ['x = 1;'] });
    await user.click(screen.getByRole('button', { name: 'Suggest a change' }));
    const suggestion = screen.getByRole('textbox', { name: 'Suggested replacement for the lines' });
    fireEvent.keyDown(suggestion, { key: 'Escape' });
    expect(props.onCancel).toHaveBeenCalledTimes(1);
    await user.type(suggestion, ' // checked');
    fireEvent.keyDown(suggestion, { key: 'Escape' });
    expect(props.onCancel).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
  });

  it('with nothing typed, cancels at once, by the button or Escape', async () => {
    const { props, user } = composer();
    fireEvent.keyDown(field(), { key: 'Escape' });
    expect(props.onCancel).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(props.onCancel).toHaveBeenCalledTimes(2);
  });

  it('with words typed, asks first, and Keep writing goes back to the same words', async () => {
    const { props, user } = composer();
    await user.type(field(), 'half a thought');
    fireEvent.keyDown(field(), { key: 'Escape' });
    expect(props.onCancel).not.toHaveBeenCalled();
    expect(screen.getByRole('alertdialog', { name: 'Discard this comment?' })).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Keep writing' }));
    expect(field()).toHaveValue('half a thought');
    expect(field()).toHaveFocus();
  });

  it('Discard cancels, and Escape in the question is Keep writing', async () => {
    const { props, user } = composer();
    await user.type(field(), 'half a thought');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    fireEvent.keyDown(screen.getByRole('alertdialog'), { key: 'Escape' });
    expect(field()).toHaveValue('half a thought');
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    await user.click(screen.getByRole('button', { name: 'Discard' }));
    expect(props.onCancel).toHaveBeenCalledTimes(1);
  });

  it('an edit asks only when it has changed something', async () => {
    const { props, user } = composer({ mode: 'edit', label: 'Edit comment', initial: { body: 'Old' } });
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Edit comment' }), { key: 'Escape' });
    expect(props.onCancel).toHaveBeenCalledTimes(1);
    await user.type(screen.getByRole('textbox', { name: 'Edit comment' }), '!');
    fireEvent.keyDown(screen.getByRole('textbox', { name: 'Edit comment' }), { key: 'Escape' });
    expect(props.onCancel).toHaveBeenCalledTimes(1);
    expect(screen.getByRole('alertdialog')).toBeInTheDocument();
  });
});

describe('unsent words', () => {
  it('wait under their key when the composer goes, and are there when it comes back', async () => {
    const { user, unmount } = composer({ draftKey: 'git-review:test' });
    await user.type(field(), 'not done yet');
    expect(readDraft('git-review:test')).toBe('not done yet');
    unmount();
    composer({ draftKey: 'git-review:test' });
    expect(field()).toHaveValue('not done yet');
    expect(screen.getByRole('button', { name: 'Post' })).toBeEnabled();
  });
});
