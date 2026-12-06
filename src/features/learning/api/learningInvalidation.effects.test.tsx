import { QueryClient } from '@tanstack/react-query';
import { expect, it, vi } from 'vitest';

import { invalidateCourseTurnEffects } from '@/features/learning/api/learningInvalidation';
import {
  STUDY_DECK_ROOT,
  learningMemoryKey,
  learningPracticeDueKey,
  learningRecallKey,
} from '@/features/learning/api/learningQueryKeys';

// The backend says what a course turn's tools change; here it says the Notebook alone.
vi.mock('@/lib/bindings', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/bindings')>()),
  COURSE_TURN_EFFECTS: ['notebook'] as const,
}));

it('reads again only the views the backend says a course turn changes', async () => {
  const views = [
    learningMemoryKey('course'),
    learningRecallKey('course'),
    [...STUDY_DECK_ROOT, 'decks'],
    learningPracticeDueKey('course'),
  ];
  const client = new QueryClient();
  for (const view of views) client.setQueryData(view, {});

  await invalidateCourseTurnEffects(client, 'course');

  expect(views.filter((view) => client.getQueryState(view)?.isInvalidated)).toEqual([
    learningMemoryKey('course'),
  ]);
  client.clear();
});
