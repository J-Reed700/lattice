import { describe, expect, it } from 'vitest';

import { isBoundChat } from './boundChats';

describe('isBoundChat', () => {
  it('binds a folder thread', () => {
    expect(isBoundChat({ explorerRoot: '/notes' })).toBe(true);
  });

  it('binds a course tutor chat', () => {
    expect(isBoundChat({ programId: 'course-1' })).toBe(true);
  });

  it('leaves a plain chat in Chat, a course tangent among them', () => {
    expect(isBoundChat({})).toBe(false);
    expect(isBoundChat({ explorerRoot: null, programId: null })).toBe(false);
  });
});
