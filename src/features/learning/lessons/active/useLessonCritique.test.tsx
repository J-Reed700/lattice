import { act, renderHook, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { ApiClient } from '@/contexts/ApiContext';
import { useLessonCritique } from '@/features/learning/lessons/active/useLessonCritique';
import type { LessonResponseCritiqueDto, LessonResponseDto } from '@/lib/bindings';
import { deferred } from '@/tests/deferred';
import { apiWrapper } from '@/tests/renderWithApi';

type Critique = ApiClient['critiqueLessonResponse'];
type Judgement = Awaited<ReturnType<Critique>>;

const labels = { idle: 'Check', pending: 'Checking', again: 'Check again', checking: 'Checking what you wrote…' };
const solid: LessonResponseCritiqueDto = { verdict: 'solid', summary: 'You named the cause.', strengths: [], gaps: [], followUpQuestion: null };
const check = (sectionIndex: number, learnerResponse: string): LessonResponseDto => ({ kind: 'check', sectionIndex, learnerResponse });
const recall = (learnerResponse: string): LessonResponseDto => ({ kind: 'from_memory', learnerResponse });

function judged(response: LessonResponseDto, critique = vi.fn<Critique>().mockResolvedValue({ ok: true, data: solid })) {
  const hook = renderHook(
    ({ programId, lessonId, current }) => useLessonCritique({ programId, lessonId, response: current, labels }),
    { initialProps: { programId: 'program-1', lessonId: 'lesson-1', current: response }, wrapper: apiWrapper({ critiqueLessonResponse: critique }) },
  );
  return { ...hook, critique };
}

describe('the critique of a response', () => {
  it('belongs to the exact target and text it judged, clearing when target or text changes', async () => {
    const { result, rerender } = judged(check(1, 'Cold slows the yeast.'));
    act(() => result.current.request());
    await waitFor(() => expect(result.current.card.critique).toEqual(solid));
    expect(result.current.label).toBe('Check again');

    // Trimmed-equivalent text for the same target still matches.
    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: check(1, '  Cold slows the yeast.  ') });
    expect(result.current.card.critique).toEqual(solid);
    expect(result.current.label).toBe('Check again');

    // Changing sectionIndex clears the critique even when learnerResponse matches.
    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: check(2, 'Cold slows the yeast.') });
    expect(result.current.card.critique).toBeUndefined();
    expect(result.current.label).toBe('Check');

    // Changing response.kind clears the critique even when learnerResponse matches.
    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: recall('Cold slows the yeast.') });
    expect(result.current.card.critique).toBeUndefined();
    expect(result.current.label).toBe('Check');

    // Changing lessonId clears the critique even when learnerResponse matches.
    rerender({ programId: 'program-1', lessonId: 'lesson-2', current: check(1, 'Cold slows the yeast.') });
    expect(result.current.card.critique).toBeUndefined();
    expect(result.current.label).toBe('Check');

    // Changing programId clears the critique even when learnerResponse matches.
    rerender({ programId: 'program-2', lessonId: 'lesson-1', current: check(1, 'Cold slows the yeast.') });
    expect(result.current.card.critique).toBeUndefined();
    expect(result.current.label).toBe('Check');

    // Returning to the original target restores it, and editing text clears it.
    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: check(1, 'Cold slows the yeast.') });
    expect(result.current.card.critique).toEqual(solid);

    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: check(1, 'Cold slows the yeast and the dough.') });
    expect(result.current.card.critique).toBeUndefined();
    expect(result.current.label).toBe('Check');
  });

  it('can be asked for only once there is something written', () => {
    const { result, rerender } = judged(recall(' \n '));
    expect(result.current.canRequest).toBe(false);

    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: recall('Cold slows the yeast.') });
    expect(result.current.canRequest).toBe(true);
  });

  it('keeps the critique object referentially stable while typing when critique state has not changed', () => {
    const { result, rerender } = judged(recall('Cold'));
    const first = result.current;

    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: recall('Cold slows the yeast.') });
    expect(result.current).toBe(first);
  });

  it('sends nothing when there is nothing written', async () => {
    const { result, critique } = judged(recall(' \n '));

    await act(async () => result.current.request());

    expect(critique).not.toHaveBeenCalled();
  });

  it('sends the text once while it is being judged', async () => {
    const { result, critique } = judged(check(1, 'Cold slows the yeast.'), vi.fn<Critique>().mockReturnValue(deferred<Judgement>().promise));
    await act(async () => result.current.request());
    await waitFor(() => expect(result.current.canRequest).toBe(false));

    await act(async () => result.current.request());

    expect(critique).toHaveBeenCalledTimes(1);
  });

  it('does not hold the learner to a request for text they have since changed', async () => {
    const earlier = deferred<Judgement>();
    const later = deferred<Judgement>();
    const { result, rerender, critique } = judged(
      check(1, 'Cold slows the yeast.'),
      vi.fn<Critique>().mockReturnValueOnce(earlier.promise).mockReturnValueOnce(later.promise),
    );
    act(() => result.current.request());
    await waitFor(() => expect(result.current.card.isPending).toBe(true));
    expect(result.current.label).toBe('Checking');
    expect(result.current.canRequest).toBe(false);

    rerender({ programId: 'program-1', lessonId: 'lesson-1', current: check(1, 'Cold slows the yeast and the dough.') });
    expect(result.current.card).toEqual({ isPending: false, checking: labels.checking, error: null });
    expect(result.current.label).toBe('Check');
    expect(result.current.canRequest).toBe(true);

    await act(async () => result.current.request());
    await waitFor(() => expect(result.current.card.isPending).toBe(true));
    expect(critique).toHaveBeenCalledTimes(2);
    expect(critique).toHaveBeenLastCalledWith({ programId: 'program-1', lessonId: 'lesson-1', response: check(1, 'Cold slows the yeast and the dough.') });

    // The critique of the earlier text lands late, and says nothing of the text now written.
    await act(async () => earlier.resolve({ ok: true, data: { ...solid, summary: 'About the earlier text.' } }));
    expect(result.current.card.critique).toBeUndefined();
    expect(result.current.card.isPending).toBe(true);

    await act(async () => later.resolve({ ok: true, data: solid }));
    await waitFor(() => expect(result.current.card.critique).toEqual(solid));
    expect(result.current.label).toBe('Check again');
  });
});
