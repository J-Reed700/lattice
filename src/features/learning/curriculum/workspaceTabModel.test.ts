import { describe, expect, it } from 'vitest';

import { panelNaming, visibleTabs } from './workspaceTabModel';

describe('visibleTabs', () => {
  it('offers an accepted course every tab, with Plan, Canvas and Import & export behind More', () => {
    const { primary, more } = visibleTabs(true);
    expect(primary.map((tab) => tab.label)).toEqual(['Lessons', 'Practice', 'Quizzes', 'Recall', 'Notebook', 'Tutor', 'Sources']);
    expect(more.map((tab) => tab.label)).toEqual(['Plan', 'Canvas', 'Import & export']);
  });

  it('offers a draft course Lessons and Sources, and Import & export behind More', () => {
    const { primary, more } = visibleTabs(false);
    expect(primary.map((tab) => tab.id)).toEqual(['lessons', 'sources']);
    expect(more.map((tab) => tab.id)).toEqual(['portability']);
  });
});

describe('panelNaming', () => {
  it('names the panel by the tab the strip shows for it', () => {
    expect(panelNaming('quizzes', true)).toEqual({ 'aria-labelledby': 'workspace-tab-quizzes' });
  });

  it('names the panel by what the tab is called when the strip has no tab for it', () => {
    expect(panelNaming('plan', true)).toEqual({ 'aria-label': 'Plan' });
    expect(panelNaming('starting_point', true)).toEqual({ 'aria-label': 'Starting point' });
  });

  it('does not point a draft course at a tab its strip leaves out', () => {
    expect(panelNaming('quizzes', false)).toEqual({ 'aria-label': 'Quizzes' });
    expect(panelNaming('lessons', false)).toEqual({ 'aria-labelledby': 'workspace-tab-lessons' });
  });
});
