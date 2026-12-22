import { QueryClient, QueryObserver } from '@tanstack/react-query';
import { waitFor } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import {
  LEARNING_ALL_TANGENTS_KEY,
  LEARNING_PRACTICE_SESSION_ROOT,
  LEARNING_PROGRAMS_KEY,
  LEARNING_QUIZ_FORM_ROOT,
  STUDY_DECKS_KEY,
  learningCanvasKey,
  learningCourseIndexStatusKey,
  learningCoursePlanKey,
  learningCourseTangentsKey,
  learningExerciseSessionsKey,
  learningLessonAuditKey,
  learningLessonEvidenceKey,
  learningMemoryKey,
  learningPortabilityKey,
  learningPracticalWorkspaceKey,
  learningPracticeDueKey,
  learningPracticeFitKey,
  learningPracticeProfileKey,
  learningPracticeWorkspaceKey,
  learningQuizOverviewKey,
  learningRecallKey,
  learningSourceTrustKey,
  learningVerifierAuditKey,
  tutorChatsKey,
} from '@/features/learning/api/learningQueryKeys';
import { resetPortabilityRunStore, usePortabilityRunStore } from '@/features/learning/portability/portabilityRunStore';
import type { LearningPackImportPreviewDto } from '@/lib/bindings';
import { registerPendingSave } from '@/lib/pendingSaves';
import { createTestApi } from '@/tests/apiClient';
import { deferred } from '@/tests/deferred';
import { ok } from '@/tests/learningStudioFixtures';

const applyLearningPackImport = vi.fn();
const api = createTestApi({ applyLearningPackImport });

/** The portability workspace an import answers with: the course it wrote. */
const imported = (programId: string) => ok({ programId, exports: [], importPreviews: [] });

/** A pack the Import screen previewed, ready to apply. */
const previewed = { id: 'preview', canApply: true, incomingProgramTitle: 'Glazing', manifest: { rootSha256: 'hash' } } as LearningPackImportPreviewDto;

beforeEach(() => {
  applyLearningPackImport.mockReset().mockResolvedValue(imported('course'));
  usePortabilityRunStore.setState((state) => ({ importFlow: { ...state.importFlow, preview: previewed } }));
});
afterEach(() => resetPortabilityRunStore());

const workspaceKeys = [
  learningMemoryKey,
  learningCanvasKey,
  learningRecallKey,
  learningCoursePlanKey,
  learningPracticeWorkspaceKey,
  learningPracticalWorkspaceKey,
  learningPracticeProfileKey,
  learningPracticeFitKey,
  learningPracticeDueKey,
  learningExerciseSessionsKey,
  learningQuizOverviewKey,
  learningVerifierAuditKey,
];

const newClient = () => new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });

/** Applies the previewed pack as the Import screen does. */
const applyImport = (client: QueryClient) => usePortabilityRunStore.getState().applyImport(api, client);

it.each([true, false])('refreshes all imported workspaces (mounted: %s) without resetting another course', async (mounted) => {
  const client = newClient();
  const reads = workspaceKeys.map(key => {
    const queryKey = key('course');
    client.setQueryData(queryKey, { programId: 'course', value: 'before' });
    client.setQueryData(key('other'), { programId: 'other', value: 'untouched' });
    const queryFn = vi.fn().mockResolvedValue({ programId: 'course', value: 'after' });
    const observer = new QueryObserver(client, { queryKey, queryFn });
    return { queryKey, queryFn, unsubscribe: mounted ? observer.subscribe(() => {}) : () => {} };
  });
  expect(await applyImport(client)).toEqual({ programId: 'course', title: 'Glazing' });
  for (const { queryKey, queryFn, unsubscribe } of reads) {
    expect(client.getQueryData(queryKey)).toEqual(mounted ? { programId: 'course', value: 'after' } : undefined);
    expect(queryFn).toHaveBeenCalledTimes(mounted ? 1 : 0);
    unsubscribe();
  }
  for (const key of workspaceKeys) expect(client.getQueryData(key('other'))).toEqual({ programId: 'other', value: 'untouched' });
  client.clear();
});

it('reads the imported course’s tangents, tutor chats and study decks again, and no other course’s', async () => {
  const client = newClient();
  const touched = [learningCourseTangentsKey('course'), LEARNING_ALL_TANGENTS_KEY, tutorChatsKey('course'), STUDY_DECKS_KEY];
  const untouched = [learningCourseTangentsKey('other'), tutorChatsKey('other')];
  for (const key of [...touched, ...untouched]) client.setQueryData(key, []);

  await applyImport(client);

  expect(touched.filter((key) => !client.getQueryState(key)?.isInvalidated)).toEqual([]);
  expect(untouched.filter((key) => client.getQueryState(key)?.isInvalidated)).toEqual([]);
  client.clear();
});

it.each([['practice-session', LEARNING_PRACTICE_SESSION_ROOT], ['quiz-form', LEARNING_QUIZ_FORM_ROOT]] as const)('drops deleted %s snapshots and prevents an older in-flight read overwriting the import', async (_name, root) => {
  const client = newClient();
  const late = deferred<{ programId: string; value: string }>();
  const key = [...root, 'same-id'];
  client.setQueryData(key, { programId: 'course', value: 'before' });
  client.setQueryData([...root, 'deleted-id'], { programId: 'course', value: 'deleted' });
  client.setQueryData([...root, 'other-id'], { programId: 'other', value: 'untouched' });
  const queryFn = vi.fn().mockReturnValueOnce(late.promise).mockResolvedValue({ programId: 'course', value: 'after' });
  const observer = new QueryObserver(client, { queryKey: key, queryFn });
  const unsubscribe = observer.subscribe(() => {});
  void observer.refetch();
  await waitFor(() => expect(queryFn).toHaveBeenCalledTimes(1));
  await applyImport(client);
  late.resolve({ programId: 'course', value: 'late old data' });
  await waitFor(() => expect(client.getQueryData(key)).toEqual({ programId: 'course', value: 'after' }));
  expect(queryFn).toHaveBeenCalledTimes(2);
  expect(client.getQueryData([...root, 'deleted-id'])).toBeUndefined();
  expect(client.getQueryData([...root, 'other-id'])).toEqual({ programId: 'other', value: 'untouched' });
  unsubscribe(); client.clear();
});

it('targets the imported copy, leaving the original course intact', async () => {
  const client = newClient();
  applyLearningPackImport.mockResolvedValue(imported('copy'));
  const copyTrust = learningSourceTrustKey({ programId: 'copy', sourceIds: ['s1'], claim: null, includeImpact: false });
  const courseTrust = learningSourceTrustKey({ programId: 'course', sourceIds: ['s1'], claim: null, includeImpact: false });
  client.setQueryData(learningMemoryKey('course'), 'original');
  client.setQueryData(learningMemoryKey('copy'), 'stale copy');
  client.setQueryData(learningLessonEvidenceKey('copy', 'copied-lesson', 1), { sourcesCurrent: true });
  client.setQueryData(learningLessonAuditKey('copy', 'copied-lesson'), { status: 'stale' });
  client.setQueryData(learningLessonAuditKey('course', 'lesson-1'), { status: 'original' });
  client.setQueryData(copyTrust, { level: 'stale' });
  client.setQueryData(courseTrust, { level: 'original' });
  client.setQueryData(learningCourseIndexStatusKey('copy'), { state: 'stale' });
  client.setQueryData(learningCourseIndexStatusKey('course'), { state: 'original' });
  client.setQueryData(LEARNING_PROGRAMS_KEY, []);

  await applyImport(client);

  expect(client.getQueryData(learningMemoryKey('copy'))).toBeUndefined();
  expect(client.getQueryData(learningMemoryKey('course'))).toBe('original');
  expect(client.getQueryData(learningLessonAuditKey('copy', 'copied-lesson'))).toBeUndefined();
  expect(client.getQueryData(learningLessonAuditKey('course', 'lesson-1'))).toEqual({ status: 'original' });
  expect(client.getQueryData(learningPortabilityKey('copy'))).toEqual({ programId: 'copy', exports: [], importPreviews: [] });
  expect(client.getQueryState(learningLessonEvidenceKey('copy', 'copied-lesson', 1))?.isInvalidated).toBe(true);
  expect(client.getQueryState(copyTrust)?.isInvalidated).toBe(true);
  expect(client.getQueryState(courseTrust)?.isInvalidated).toBe(false);
  expect(client.getQueryState(learningCourseIndexStatusKey('copy'))?.isInvalidated).toBe(true);
  expect(client.getQueryState(learningCourseIndexStatusKey('course'))?.isInvalidated).toBe(false);
  expect(client.getQueryState(LEARNING_PROGRAMS_KEY)?.isInvalidated).toBe(true);
  client.clear();
});

it('waits for pending saves and refuses to import when a save fails', async () => {
  const client = newClient();
  const save = deferred<boolean>();
  const unregister = registerPendingSave(() => save.promise);
  try {
    const importing = applyImport(client);
    await Promise.resolve();
    expect(applyLearningPackImport).not.toHaveBeenCalled();
    save.resolve(false);
    expect(await importing).toBeNull();
    expect(usePortabilityRunStore.getState().importFlow.failure?.message).toContain('could not be saved before importing');
    expect(applyLearningPackImport).not.toHaveBeenCalled();
  } finally {
    unregister(); client.clear();
  }
});
