import { afterEach, describe, expect, it } from 'vitest';

import { setFolderThreadHost } from '@/features/chat/model/folderThreadHost';
import { setReviewThreadHost } from '@/features/chat/model/reviewThreadHost';
import type { ExplorerFocusDto, GitReviewFocusDto } from '@/lib/bindings';
import type { Conversation, ToolPreferences } from '@/types/conversation';

import { withSurfaceFocus } from '../turnFocus';

const explorerFocus: ExplorerFocusDto = { openPath: 'src/main.rs', selection: { startLine: 3, endLine: 4 } };
const reviewFocus: GitReviewFocusDto = {
  reviewId: 'r1',
  snapshotId: 's1',
  path: 'src/a.rs',
  side: 'head',
  selection: null,
  visiblePaths: ['src/a.rs'],
};
const preferences: ToolPreferences = { knowledgeBase: true, webSearch: false };

const conversation = (overrides: Partial<Conversation> = {}): Conversation => ({
  id: 'c1',
  title: 'A thread',
  updatedAt: '2026-12-11T00:00:00Z',
  ...overrides,
});

const folderHost = () => setFolderThreadHost({ focusFor: (root) => (root === '/project' ? explorerFocus : null), reveal: () => undefined, openFile: () => undefined });
const reviewHost = () => setReviewThreadHost({ focusFor: (id) => (id === 'r1' ? reviewFocus : null), reveal: () => undefined, revealOnDisk: () => undefined });

afterEach(() => {
  setFolderThreadHost(null);
  setReviewThreadHost(null);
});

describe('what a turn carries from the surface its conversation is bound to', () => {
  it('is the folder\'s open file and lines for a folder thread', () => {
    folderHost();
    expect(withSurfaceFocus(conversation({ explorerRoot: '/project' }), preferences)).toEqual({ ...preferences, explorerFocus });
  });

  it('is the review\'s focus for a review thread', () => {
    reviewHost();
    expect(withSurfaceFocus(conversation({ explorerRoot: '/project', reviewId: 'r1' }), preferences)).toEqual({
      ...preferences,
      gitReviewFocus: reviewFocus,
    });
  });

  it('is never the folder\'s focus for a review thread, though it is bound to the folder too', () => {
    folderHost();
    reviewHost();
    const carried = withSurfaceFocus(conversation({ explorerRoot: '/project', reviewId: 'r1' }), preferences);
    expect(carried).not.toHaveProperty('explorerFocus');
    expect(carried).toHaveProperty('gitReviewFocus');
  });

  it('adds the focus to a turn sent without preferences, as a regenerate is', () => {
    reviewHost();
    expect(withSurfaceFocus(conversation({ reviewId: 'r1' }), undefined)).toEqual({ gitReviewFocus: reviewFocus });
  });

  it('leaves the turn as it was when the review page is not open', () => {
    expect(withSurfaceFocus(conversation({ explorerRoot: '/project', reviewId: 'r1' }), preferences)).toBe(preferences);
  });

  it('leaves the turn as it was when the page shows another review', () => {
    reviewHost();
    expect(withSurfaceFocus(conversation({ reviewId: 'r2' }), preferences)).toBe(preferences);
  });

  it('leaves a folder thread as it was when the folder is not the one shown', () => {
    folderHost();
    expect(withSurfaceFocus(conversation({ explorerRoot: '/elsewhere' }), preferences)).toBe(preferences);
  });

  it('leaves an ordinary conversation, or none, alone', () => {
    folderHost();
    reviewHost();
    expect(withSurfaceFocus(conversation(), preferences)).toBe(preferences);
    expect(withSurfaceFocus(undefined, preferences)).toBe(preferences);
    expect(withSurfaceFocus(undefined, undefined)).toBeUndefined();
  });
});
