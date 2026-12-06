import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it } from 'vitest';

import { useLessonDraft, useLessonFlag } from '@/features/learning/lessons/active/useLessonDraft';

describe('useLessonDraft and useLessonFlag', () => {
  beforeEach(() => {
    localStorage.clear();
  });

  it('re-reads localStorage when key changes while mounted without overwriting the new key', () => {
    localStorage.setItem('lattice.lesson-draft.lesson-1.check.0', 'Draft for lesson 1');
    localStorage.setItem('lattice.lesson-draft.lesson-2.check.0', 'Draft for lesson 2');

    const { result, rerender } = renderHook(({ draftKey }) => useLessonDraft(draftKey), {
      initialProps: { draftKey: 'lesson-1.check.0' },
    });

    expect(result.current[0]).toBe('Draft for lesson 1');

    rerender({ draftKey: 'lesson-2.check.0' });
    expect(result.current[0]).toBe('Draft for lesson 2');
    expect(localStorage.getItem('lattice.lesson-draft.lesson-2.check.0')).toBe('Draft for lesson 2');

    rerender({ draftKey: 'lesson-3.check.0' });
    expect(result.current[0]).toBe('');
    expect(localStorage.getItem('lattice.lesson-draft.lesson-3.check.0')).toBeNull();

    act(() => result.current[1]('New draft for lesson 3'));
    expect(result.current[0]).toBe('New draft for lesson 3');
    expect(localStorage.getItem('lattice.lesson-draft.lesson-3.check.0')).toBe('New draft for lesson 3');
    expect(localStorage.getItem('lattice.lesson-draft.lesson-1.check.0')).toBe('Draft for lesson 1');
    expect(localStorage.getItem('lattice.lesson-draft.lesson-2.check.0')).toBe('Draft for lesson 2');
  });

  it('re-reads flag state when key changes while mounted', () => {
    const { result, rerender } = renderHook(({ flagKey }) => useLessonFlag(flagKey), {
      initialProps: { flagKey: 'lesson-1.check.0.revealed' },
    });

    expect(result.current[0]).toBe(false);
    act(() => result.current[1]());
    expect(result.current[0]).toBe(true);

    rerender({ flagKey: 'lesson-2.check.0.revealed' });
    expect(result.current[0]).toBe(false);
    expect(localStorage.getItem('lattice.lesson-draft.lesson-2.check.0.revealed')).toBeNull();

    rerender({ flagKey: 'lesson-1.check.0.revealed' });
    expect(result.current[0]).toBe(true);
  });
});
