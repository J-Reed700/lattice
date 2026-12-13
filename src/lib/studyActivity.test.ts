import { invoke } from '@tauri-apps/api/core';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { learningApi } from '@/features/learning/api/client';
import { studyApi } from '@/features/study/api/client';
import { apiCall } from '@/shared/ipc/transport';

import { queryClient } from './queryClient';
import { beginStudyActivity, dismissStudyActivity, STUDY_ACTIVITY_KEY, type StudyActivity } from './studyActivity';

const activities = () => queryClient.getQueryData<StudyActivity[]>(STUDY_ACTIVITY_KEY) ?? [];

beforeEach(() => { vi.useFakeTimers(); queryClient.clear(); vi.mocked(invoke).mockReset(); });
afterEach(() => { queryClient.clear(); vi.useRealTimers(); });

describe('Study request activity', () => {
  it('tracks a real IPC promise beyond long waits without aborting, retrying, or recording its payload', async () => {
    let resolve!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    const request: Parameters<typeof learningApi.requestLearningTutorResponse>[0] = { programId: 'biology', sessionId: 'session', expectedRevision: 1, requestKind: 'question', prompt: 'PRIVATE ANSWER', hintLevel: null, operationId: 'operation' };
    const result = learningApi.requestLearningTutorResponse(request);
    expect(activities()).toEqual([]);
    await vi.advanceTimersByTimeAsync(800);
    expect(activities()).toMatchObject([{ status: 'pending', title: 'Preparing tutor feedback', destination: { programId: 'biology', tab: 'workbench' } }]);
    await vi.advanceTimersByTimeAsync(45 * 60_000);
    expect(activities()[0].status).toBe('pending');
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(activities())).not.toContain('PRIVATE ANSWER');
    resolve({ result: 'PRIVATE RESULT' });
    expect(await result).toEqual({ ok: true, data: { result: 'PRIVATE RESULT' } });
    expect(activities()[0].status).toBe('completed');
    expect(JSON.stringify(activities())).not.toContain('PRIVATE RESULT');
  });

  it('retains the actual failure and never retries a model mutation automatically', async () => {
    let reject!: (error: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise((_done, fail) => { reject = fail; }));
    const result = learningApi.generateLearningCardDrafts({ programId: 'rust' } as Parameters<typeof learningApi.generateLearningCardDrafts>[0]);
    await vi.advanceTimersByTimeAsync(900);
    reject('The model connection closed.');
    expect(await result).toMatchObject({ ok: false, error: 'The model connection closed.' });
    expect(activities()).toMatchObject([{ status: 'failed', error: 'The model connection closed.' }]);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(invoke).toHaveBeenCalledTimes(1);
  });

  it('keeps fast reads quiet, but gives any slow Study command a fallback', async () => {
    const fast = beginStudyActivity('learning', 'get_learning_program', { id: 'course' })!;
    fast.finish();
    await vi.advanceTimersByTimeAsync(5000);
    expect(activities()).toEqual([]);
    const future = beginStudyActivity('learning', 'get_learning_future_workspace', { id: 'course' })!;
    await vi.advanceTimersByTimeAsync(4000);
    expect(activities()).toMatchObject([{ status: 'pending', destination: { programId: 'course' } }]);
    future.finish();
  });

  it('names a slow read of the review drills and leads to them in the course', async () => {
    const read = beginStudyActivity('learning', 'course_drills', { programId: 'course-1', language: null })!;
    await vi.advanceTimersByTimeAsync(4000);
    expect(activities()).toMatchObject([{ status: 'pending', title: 'Loading your review drills', destination: { programId: 'course-1', tab: 'drills' } }]);
    read.finish();
  });

  it('names a slow start of a review drill and leads to the drills in the course', async () => {
    const start = beginStudyActivity('learning', 'start_course_drill', { programId: 'course-1', lessonId: null, material: { kind: 'passage' }, mode: 'practice', lines: 10, issues: 3 })!;
    await vi.advanceTimersByTimeAsync(4000);
    expect(activities()).toMatchObject([{ status: 'pending', title: 'Starting your review drill', destination: { programId: 'course-1', tab: 'drills' } }]);
    start.finish();
  });

  it('shows no receipt for planning a course: it only queues the plan job', () => {
    expect(beginStudyActivity('learning', 'plan_learning_course', { request: { programId: 'course-1' } })).toBeUndefined();
    expect(activities()).toEqual([]);
  });

  it('names a slow change to planned topics and leads to the course lessons', async () => {
    const change = beginStudyActivity('learning', 'change_learning_course_plan_entries', { request: { programId: 'course-1' } })!;
    await vi.advanceTimersByTimeAsync(1000);
    expect(activities()).toMatchObject([{ status: 'pending', title: 'Changing the planned topics', destination: { programId: 'course-1', tab: 'lessons' } }]);
    change.finish();
  });

  it('reads a slow read of the plan as the course, not the learning plan', async () => {
    const read = beginStudyActivity('learning', 'get_learning_course_plan', { programId: 'course-1' })!;
    await vi.advanceTimersByTimeAsync(4000);
    expect(activities()).toMatchObject([{ status: 'pending', title: 'Loading your course', destination: { programId: 'course-1', tab: 'lessons' } }]);
    read.finish();
  });

  it.each(['edit_learning_course_plan_entry', 'undo_learning_course_plan_entry'])('reads a slow %s as an update to the course', async (command) => {
    const write = beginStudyActivity('learning', command, { request: { programId: 'course-1' } })!;
    await vi.advanceTimersByTimeAsync(4000);
    expect(activities()).toMatchObject([{ status: 'pending', title: 'Updating your course', destination: { programId: 'course-1', tab: 'lessons' } }]);
    write.finish();
  });

  it('does not duplicate existing progress or mistake a queued job for completed work', () => {
    for (const command of ['prepare_learning_lesson', 'generate_learning_program', 'repair_learning_outline', 'list_learning_outline_runs', 'start_learning_generation_job', 'retry_learning_generation_job', 'start_learning_practical_run']) {
      expect(beginStudyActivity('learning', command)).toBeUndefined();
    }
    expect(beginStudyActivity('conversation', 'send_message')).toBeUndefined();
  });

  it('distinguishes saving diagnostic answers from asking the model to grade them', async () => {
    const save = beginStudyActivity('learning', 'submit_learning_diagnostic', { request: { programId: 'course', saveOnly: true } })!;
    await vi.advanceTimersByTimeAsync(800);
    expect(activities()).toEqual([]);
    await vi.advanceTimersByTimeAsync(3200);
    expect(activities()[0].title).toBe('Saving your starting-point answers');
    expect(activities()[0].detail).not.toContain('model');
    save.finish();
  });

  it('bounds finished receipts without ever evicting or dismissing active requests', async () => {
    const pending = beginStudyActivity('learning', 'start_learning_diagnostic')!;
    await vi.advanceTimersByTimeAsync(800);
    const id = activities()[0].id;
    for (let i = 0; i < 15; i++) {
      const finished = beginStudyActivity('learning', 'start_learning_diagnostic')!;
      await vi.advanceTimersByTimeAsync(800);
      finished.finish();
    }
    expect(activities()).toHaveLength(13);
    dismissStudyActivity(id);
    expect(activities().some(item => item.id === id)).toBe(true);
    dismissStudyActivity();
    expect(activities()).toMatchObject([{ id, status: 'pending' }]);
    pending.finish();
  });

  it('links a completed flashcard generation to its saved deck', async () => {
    const generation = beginStudyActivity('study', 'generate_study_deck')!;
    await vi.advanceTimersByTimeAsync(800);
    generation.finish(undefined, { id: 'deck-biology', cards: ['private'] });
    expect(activities()[0].destination).toMatchObject({ flashcards: true, deckId: 'deck-biology' });
    expect(JSON.stringify(activities())).not.toContain('private');
  });

  it('publishes a receipt for a slow deck generation made through the Study client', async () => {
    let resolve!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    const result = studyApi.generateStudyDeck({ documentIds: ['doc'] } as Parameters<typeof studyApi.generateStudyDeck>[0]);
    await vi.advanceTimersByTimeAsync(800);
    expect(activities()).toMatchObject([{ status: 'pending', title: 'Creating your flashcard deck' }]);
    resolve({ id: 'deck-1' });
    await result;
    expect(activities()[0]).toMatchObject({ status: 'completed', destination: { flashcards: true, deckId: 'deck-1' } });
  });

  it('publishes a receipt for create_interview_study_deck with tab undefined and extracts deckId on finish', async () => {
    let resolve!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise((done) => { resolve = done; }));
    const result = studyApi.createInterviewStudyDeck({ programId: 'course-1', activityId: 'act-1', targetAt: null });
    await vi.advanceTimersByTimeAsync(4000);
    expect(activities()).toMatchObject([{
      status: 'pending',
      title: 'Creating your interview recall deck',
      destination: { flashcards: true, tab: undefined, programId: undefined },
    }]);
    resolve({ id: 'deck-interview' });
    await result;
    expect(activities()[0]).toMatchObject({
      status: 'completed',
      destination: { flashcards: true, deckId: 'deck-interview', tab: undefined, programId: undefined },
    });
  });

  it('withdraws the receipt of a save or export whose dialog was closed, and keeps one that wrote a file', async () => {
    let resolve!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    const request: Parameters<typeof learningApi.saveLearningPackAs>[0] = { programId: 'course', operationId: 'operation', options: { includeEvidence: true, includePracticalArtifacts: true, includeSourceBodies: false, sourceBodyRedistributionConfirmed: false } };
    const cancelled = learningApi.saveLearningPackAs(request);
    await vi.advanceTimersByTimeAsync(800);
    expect(activities()).toMatchObject([{ status: 'pending', command: 'save_learning_pack_as', destination: { programId: 'course', tab: 'portability' } }]);
    resolve({ outcome: 'cancelled' });
    expect(await cancelled).toEqual({ ok: true, data: { outcome: 'cancelled' } });
    expect(activities()).toEqual([]);

    const exportAll = beginStudyActivity('learning', 'export_all_learning_packs', { request: { operationId: 'batch' } })!;
    await vi.advanceTimersByTimeAsync(800);
    expect(activities()).toMatchObject([{ status: 'pending', command: 'export_all_learning_packs' }]);
    exportAll.finish(undefined, { outcome: 'cancelled' });
    expect(activities()).toEqual([]);

    const saved = beginStudyActivity('learning', 'save_learning_pack_as', { request: { programId: 'course' } })!;
    await vi.advanceTimersByTimeAsync(800);
    saved.finish(undefined, { outcome: 'saved', export: { destinationPath: '/Volumes/USB/course.lattice-learning' } });
    expect(activities()).toMatchObject([{ status: 'completed', command: 'save_learning_pack_as' }]);
    expect(JSON.stringify(activities())).not.toContain('/Volumes/USB');
  });

  it('leaves the shared transport feature-neutral: a plain apiCall publishes no receipt', async () => {
    let resolve!: (value: unknown) => void;
    vi.mocked(invoke).mockImplementationOnce(() => new Promise(done => { resolve = done; }));
    const result = apiCall('start_learning_diagnostic', { request: { operationId: 'operation', programId: 'course', expectedRevision: 1 } });
    await vi.advanceTimersByTimeAsync(5_000);
    expect(activities()).toEqual([]);
    resolve(null);
    await result;
    expect(activities()).toEqual([]);
  });
});
