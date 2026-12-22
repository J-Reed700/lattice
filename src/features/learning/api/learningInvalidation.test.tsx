import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, it, vi } from 'vitest';

import { useLearningLessonEvidence, useLearningOutlineEvidence } from '@/features/learning/api/evidenceQueries';
import { invalidateCourseTurnEffects, invalidateLearningSourcesAdded } from '@/features/learning/api/learningInvalidation';
import {
  learningCourseIndexStatusKey,
  learningLessonEvidenceKey,
  learningMemoryKey,
  learningOutlineEvidenceKey,
  learningPlanKey,
  learningPortabilityKey,
  learningPracticeDueKey,
  learningProgramKey,
  learningRecallKey,
  learningSourceSearchPrefix,
  learningSourceTrustKey,
  learningSourcesKey,
  LEARNING_PROGRAMS_KEY,
  STUDY_DECK_ROOT,
} from '@/features/learning/api/learningQueryKeys';
import { useDeleteLearningSourceV2, useReimportLearningSource } from '@/features/learning/portability/useLearningPortability';
import { useAddLearningTextSource, useAdoptLearningSourceVersion, useRefreshLearningSource } from '@/features/learning/sources/useLearningSources';
import type { AddLearningTextSourceRequestDto, AdoptLearningSourceVersionRequestDto, DeleteLearningSourceRequestDto, RefreshLearningSourceRequestDto, ReimportLearningSourceRequestDto } from '@/lib/bindings';

const api = vi.hoisted(() => ({ lesson: vi.fn(), outline: vi.fn(), source: vi.fn() }));
vi.mock('@/lib/api', () => ({ default: {
  getLearningLessonEvidence: api.lesson,
  getLearningOutlineEvidence: api.outline,
  addLearningTextSource: api.source,
  adoptLearningSourceVersion: api.source,
  refreshLearningSource: api.source,
  deleteLearningSource: api.source,
  reimportLearningSource: api.source,
} }));

beforeEach(() => {
  vi.resetAllMocks();
  api.source.mockResolvedValue({ ok: true, data: { programId: 'course', sources: [] } });
  api.lesson.mockResolvedValue({ ok: true, data: { sourcesCurrent: false } });
  api.outline.mockResolvedValue({ ok: true, data: { citations: [], contentSha256: 'updated' } });
});

function setup(enabled = false) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(learningLessonEvidenceKey('course', 'lesson', 1), { sourcesCurrent: true });
  client.setQueryData(learningOutlineEvidenceKey('course', 1), { citations: [], contentSha256: 'old' });
  client.setQueryData(learningLessonEvidenceKey('other', 'lesson', 1), { sourcesCurrent: true });
  client.setQueryData(learningProgramKey('course'), { summary: { revision: 1 } });
  client.setQueryData(LEARNING_PROGRAMS_KEY, []);
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  const hook = renderHook(({ enabled }) => ({
    lesson: useLearningLessonEvidence('course', 'lesson', 1, enabled),
    outline: useLearningOutlineEvidence('course', 1, enabled),
    add: useAddLearningTextSource(), adopt: useAdoptLearningSourceVersion(), refresh: useRefreshLearningSource(),
    remove: useDeleteLearningSourceV2('course'), reimport: useReimportLearningSource('course'),
  }), { initialProps: { enabled }, wrapper });
  return { ...hook, client };
}

it.each(['add', 'adopt', 'refresh', 'remove', 'reimport'] as const)('invalidates inactive citations after %s even when the program revision stays unchanged', async (mutation) => {
  const { result, rerender, client, unmount } = setup();
  await act(async () => {
    // These tests exercise mutation completion/cache ownership; IPC request
    // validation is covered by the API contract tests.
    const request = {} as AddLearningTextSourceRequestDto & AdoptLearningSourceVersionRequestDto & RefreshLearningSourceRequestDto & DeleteLearningSourceRequestDto & ReimportLearningSourceRequestDto;
    await result.current[mutation].mutateAsync(request);
  });
  expect(client.getQueryState(learningLessonEvidenceKey('course', 'lesson', 1))?.isInvalidated).toBe(true);
  expect(client.getQueryState(learningOutlineEvidenceKey('course', 1))?.isInvalidated).toBe(true);
  expect(client.getQueryState(learningProgramKey('course'))?.isInvalidated).toBe(true);
  expect(client.getQueryState(learningLessonEvidenceKey('other', 'lesson', 1))?.isInvalidated).toBe(false);
  expect(api.lesson).not.toHaveBeenCalled();
  rerender({ enabled: true });
  await waitFor(() => expect(result.current.lesson.data?.sourcesCurrent).toBe(false));
  expect(result.current.outline.data?.contentSha256).toBe('updated');
  unmount();
  client.clear();
});

it('refreshes open evidence immediately after a source change', async () => {
  const { result, client, unmount } = setup(true);
  await act(async () => { await result.current.adopt.mutateAsync({} as AdoptLearningSourceVersionRequestDto); });
  await waitFor(() => expect(result.current.lesson.data?.sourcesCurrent).toBe(false));
  expect(api.lesson).toHaveBeenCalledTimes(1);
  expect(api.outline).toHaveBeenCalledTimes(1);
  unmount();
  client.clear();
});

function seeded(keys: (readonly unknown[])[]) {
  const client = new QueryClient();
  for (const key of keys) client.setQueryData(key, {});
  const invalidated = () => keys.filter((key) => client.getQueryState(key)?.isInvalidated);
  return { client, invalidated };
}

it('invalidates exactly the views a course turn can change', async () => {
  const touched = [learningMemoryKey('course'), learningRecallKey('course'), [...STUDY_DECK_ROOT, 'decks'], learningPracticeDueKey('course')];
  const untouched = [learningMemoryKey('other'), learningRecallKey('other'), learningPracticeDueKey('other'), learningPlanKey('course'), learningProgramKey('course')];
  const { client, invalidated } = seeded([...touched, ...untouched]);
  await invalidateCourseTurnEffects(client, 'course');
  expect(invalidated()).toEqual(touched);
  client.clear();
});

it('invalidates the program and every source view when sources may have been added', async () => {
  const courseTrust = learningSourceTrustKey({ programId: 'course', sourceIds: ['s1'], claim: null, includeImpact: false });
  const otherTrust = learningSourceTrustKey({ programId: 'other', sourceIds: ['s1'], claim: null, includeImpact: false });
  const touched = [
    learningProgramKey('course'),
    LEARNING_PROGRAMS_KEY,
    learningPlanKey('course'),
    learningSourcesKey('course'),
    learningSourceSearchPrefix('course'),
    courseTrust,
    learningCourseIndexStatusKey('course'),
  ];
  const untouched = [
    learningProgramKey('other'),
    learningSourcesKey('other'),
    learningMemoryKey('course'),
    otherTrust,
    learningCourseIndexStatusKey('other'),
  ];
  const { client, invalidated } = seeded([...touched, ...untouched]);
  await invalidateLearningSourcesAdded(client, 'course');
  expect(invalidated()).toEqual(touched);
  client.clear();
});

it('invalidates learningPortabilityKey, source trust, and course index status on useAddLearningTextSource', async () => {
  const { result, client, unmount } = setup();
  const courseTrust = learningSourceTrustKey({ programId: 'course', sourceIds: ['s1'], claim: null, includeImpact: false });
  const otherTrust = learningSourceTrustKey({ programId: 'other', sourceIds: ['s1'], claim: null, includeImpact: false });
  client.setQueryData(learningPortabilityKey('course'), {});
  client.setQueryData(learningPortabilityKey('other'), {});
  client.setQueryData(courseTrust, {});
  client.setQueryData(otherTrust, {});
  client.setQueryData(learningCourseIndexStatusKey('course'), {});
  client.setQueryData(learningCourseIndexStatusKey('other'), {});

  await act(async () => {
    await result.current.add.mutateAsync({} as AddLearningTextSourceRequestDto);
  });

  expect(client.getQueryState(learningPortabilityKey('course'))?.isInvalidated).toBe(true);
  expect(client.getQueryState(learningPortabilityKey('other'))?.isInvalidated).toBe(false);
  expect(client.getQueryState(courseTrust)?.isInvalidated).toBe(true);
  expect(client.getQueryState(otherTrust)?.isInvalidated).toBe(false);
  expect(client.getQueryState(learningCourseIndexStatusKey('course'))?.isInvalidated).toBe(true);
  expect(client.getQueryState(learningCourseIndexStatusKey('other'))?.isInvalidated).toBe(false);
  unmount();
  client.clear();
});
