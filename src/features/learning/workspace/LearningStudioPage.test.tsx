import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import '@/tests/interactionDom';
import { createMemoryRouter, RouterProvider, useLocation } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { programBuilderDraftKeys } from '@/features/learning/curriculum/programBuilderDraft';
import { resetPortabilityRunStore, usePortabilityRunStore } from '@/features/learning/portability/portabilityRunStore';
import { PROGRAM_KIND_ID } from '@/features/learning/practice/kinds';
import { formItem, quizForm, quizOverview } from '@/features/learning/quizzes/quizTestData';
import { LearningStudioPage } from '@/features/learning/workspace/LearningStudioPage';
import type { ExportAllLearningPacksResultDto, LearningGenerationJob, LearningLessonDto, LearningModuleDto, LearningProgramDto, LearningProgramSummaryDto, LearningOutlineProgressDto } from '@/lib/bindings';
import { queryClient as activityClient } from '@/lib/queryClient';
import { STUDY_ACTIVITY_KEY, type StudyActivity } from '@/lib/studyActivity';
import { readDraft } from '@/shared/drafts/drafts';
import { deferred } from '@/tests/deferred';
import { makeAppSettings } from '@/tests/fixtures/appSettings';
import type { DocumentMetadata } from '@/types/fileBrowser';


vi.mock('@/features/learning/practice/practical/PracticalWorkbenchPanel', () => ({ PracticalWorkbenchPanel: () => <label>Lab scratchpad<input aria-label="Lab scratchpad" /></label> }));
vi.mock('@/features/learning/curriculum/PlanPanel', () => ({ PlanPanel: () => <div data-testid="plan-panel">Plan view</div> }));
vi.mock('@/features/learning/canvas/CanvasPanel', () => ({ default: () => <div data-testid="canvas-panel">Canvas view</div> }));
vi.mock('@/features/learning/portability/PortabilityPanel', () => ({ PortabilityPanel: ({ programId, onImported }: { programId: string; onImported: (id: string) => void }) => <>
  <button onClick={() => onImported(programId)}>Complete test replacement</button>
  <button onClick={() => onImported('copy')}>Complete test copy</button>
</> }));
vi.mock('@/features/learning/portability/ImportCourseFlow', () => ({ ImportCourseFlow: ({ onImported }: { onImported: (id: string, title: string) => void }) => <button onClick={() => onImported('imported-1', 'Imported course')}>Complete test import</button> }));
vi.mock('@/features/learning/drills/CourseDrillsPanel', () => ({ CourseDrillsPanel: ({ programId }: { programId: string }) => <p>{`Review drills of ${programId}`}</p> }));

vi.mock('@/features/learning/practice/home/practiceHomeApi', () => ({
  practiceHomeApi: {
    getProfile: async () => ({ programId: 'program-1', details: '', language: null, interviewAt: null, company: null, role: null, revision: 0 }),
    saveProfile: vi.fn(),
    getFit: async () => ({ kinds: [{ kind: PROGRAM_KIND_ID, fit: 'fits', reason: null }] }),
    checkFit: async () => ({ kinds: [{ kind: PROGRAM_KIND_ID, fit: 'fits', reason: null }] }),
    due: async () => ({ items: [] }),
    codingSessions: async () => [],
    startPracticeSession: vi.fn(),
  },
}));

// The Practice page opens on its home; the lab is reached from History, and by its tab once the learner is in it.
async function openLab(user: ReturnType<typeof userEvent.setup>) {
  const control = screen.queryByRole('button', { name: 'Code labs and simulations' });
  await user.click(control ?? screen.getByRole('tab', { name: 'Code & simulations' }));
}

const mocks = vi.hoisted(() => ({
  list: vi.fn(), get: vi.fn(), generate: vi.fn(), repair: vi.fn(), cancel: vi.fn(), accept: vi.fn(), prepare: vi.fn(), prepareModule: vi.fn(), prepareAhead: vi.fn(), complete: vi.fn(), startQuiz: vi.fn(), form: vi.fn(),
  documents: vi.fn(), plan: vi.fn(), memory: vi.fn(), flush: vi.fn(), decks: vi.fn(), deck: vi.fn(), outlineEvidence: vi.fn(), exportAll: vi.fn(),
}));
vi.mock('@/lib/pendingSaves', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/lib/pendingSaves')>(),
  flushPendingSaves: mocks.flush,
}));
vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/api')>()), default: {
  listConversationSpaces: async () => ({ ok: true, data: [] }),
  listSpaceDocuments: async () => ({ ok: true, data: mocks.documents().map((doc: { id: string; fileName: string }) => ({ documentId: doc.id, fileName: doc.fileName, category: null, modifiedAt: null })) }),
  listLearningPrograms: mocks.list,
  getLearningProgram: mocks.get,
  getLearningOutlineEvidence: mocks.outlineEvidence,
  getLearningLessonEvidence: async () => ({ ok: true, data: null }),
  getLearningLessonClaimReview: async () => ({ ok: true, data: null }),
  generateLearningProgram: mocks.generate,
  repairLearningOutline: mocks.repair,
  cancelLearningOutline: mocks.cancel,
  acceptLearningProgram: mocks.accept,
  prepareLearningLesson: mocks.prepare,
  prepareLearningModule: mocks.prepareModule,
  prepareLearningAhead: mocks.prepareAhead,
  completeLearningLesson: mocks.complete,
  getLearningPlan: mocks.plan,
  getLearningPracticeWorkspace: async (programId: string) => ({ ok: true, data: { programId, sessions: [] } }),
  getLearningQuizOverview: async () => ({ ok: true, data: quizOverview() }),
  startLearningQuiz: mocks.startQuiz,
  getLearningAssessmentForm: mocks.form,
  getLearningMemory: mocks.memory,
  // Flashcards share the landing page; an unconfigured mock means "no decks".
  listStudyDecks: (...args: unknown[]) => mocks.decks(...args) ?? Promise.resolve({ ok: true, data: [] }),
  getStudyDeck: mocks.deck,
  exportAllLearningPacks: mocks.exportAll,
  courseIndexOpen: async () => ({ ok: true, data: null }),
  courseIndexClose: async () => ({ ok: true, data: null }),
  // A Learning model is set, so the course builder shows no model notice.
  getSettings: async () => ({ ok: true, data: settingsWithLearningModel() }),
  getDownloadedModels: async () => ({ ok: true, data: [] }),
} }));

function settingsWithLearningModel() {
  const base = makeAppSettings();
  return { ...base, llm: { ...base.llm, learningModel: { kind: 'cloud', provider: 'anthropic', model: 'claude-test' } } };
}


const source = { id: 'source-1', title: 'Field guide', url: 'https://example.org/guide', excerpt: 'A carefully chosen passage.', acquiredAt: 1_790_000_000_000 };

function lesson(id: string, title: string, ready = false): LearningLessonDto {
  return {
    id, title, objective: ready ? `Explain ${title.toLowerCase()}` : '', estimatedMinutes: 20,
    preparation: ready ? 'ready' : 'outline', deepenable: [], deepDives: [], completed: false,
    blocks: ready ? [
      { kind: 'explanation', title: 'The idea', body: 'A source-backed explanation.', sourceIds: ['source-1'] },
      { kind: 'worked_example', title: 'Worked through', body: 'A short worked example.', sourceIds: ['source-1'] },
    ] : [],
  } as LearningLessonDto;
}

function module(id: string, title: string, lessons: LearningLessonDto[]): LearningModuleDto {
  return { id, title, summary: `${title} gives the course a useful next step.`, outcomes: [`Describe ${title}`, 'Apply the core idea'], lessons };
}

function program(status: 'draft' | 'active' = 'draft', firstReady = false): LearningProgramDto {
  const modules = [
    module('module-1', 'Foundations', [lesson('lesson-1', 'Start with the idea', firstReady), lesson('lesson-2', 'Read a worked example')]),
    module('module-2', 'Putting it together', [lesson('lesson-3', 'Compare approaches'), lesson('lesson-4', 'Make a decision')]),
  ];
  const summary: LearningProgramSummaryDto = {
    id: 'program-1', title: 'A thoughtful course', goal: 'Learn to reason about these materials and use them well.',
    status, revision: status === 'active' ? 1 : 0, moduleCount: 2, lessonCount: 4, completedLessons: 0,
    currentLessonId: 'lesson-1', createdAt: 1_790_000_000_000,
  };
  return { summary, priorKnowledge: 'Some experience', minutesPerSession: 30, modelName: 'Selected model', modules, sources: [source] } as LearningProgramDto;
}

function summary(value: LearningProgramDto): LearningProgramSummaryDto { return value.summary; }
/** The same course under another id, resuming at lesson 3 (where it was left off). */
function imported(value: LearningProgramDto, id: string, title: string): LearningProgramDto {
  return { ...value, summary: { ...value.summary, id, title, currentLessonId: 'lesson-3' } };
}
function ok<T>(data: T) { return { ok: true as const, data }; }
function fail(error: string) { return { ok: false as const, error }; }

function Where() {
  return <span data-testid="search">{useLocation().search}</span>;
}

function show(path = '/studio') {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false } } });
  const router = createMemoryRouter([{ path: '/studio', element: <><LearningStudioPage /><Where /></> }], { initialEntries: [path] });
  return render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>);
}

describe('Learning Studio program workflow', () => {
  afterEach(() => activityClient.removeQueries({ queryKey: STUDY_ACTIVITY_KEY }));
  beforeEach(() => {
    vi.resetAllMocks();
    resetPortabilityRunStore();
    localStorage.clear();
    mocks.documents.mockReturnValue([{ id: 'document-1', fileName: 'Field guide.pdf', filePath: '/Field guide.pdf', fileType: 'pdf', category: 'document', language: 'en', modifiedAt: '', indexedAt: '', wordCount: 12, web: false, typeBucket: 'PDF' } satisfies DocumentMetadata]);
    mocks.memory.mockResolvedValue(ok({ programId: 'program-1', journalId: null, lessonNotes: [], studyDeck: null, drafts: [], acceptedCards: [], dueCount: 0 }));
    mocks.flush.mockResolvedValue(true);
    mocks.outlineEvidence.mockResolvedValue(ok(null));
    // A lesson that opens prepared asks to prepare ahead; unless a test cares, that call stays pending.
    mocks.prepareAhead.mockReturnValue(new Promise(() => {}));
  });

  it('surfaces an outline evidence failure in the workspace and recovers on retry', async () => {
    const current = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(current)]));
    mocks.get.mockResolvedValue(ok(current));
    mocks.outlineEvidence.mockResolvedValueOnce(fail('Saved outline evidence unavailable.')).mockResolvedValue(ok(null));
    show();
    await userEvent.click(await screen.findByRole('button', { name: /A thoughtful course/ }, { timeout: 5000 }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Outline citations could not be loaded');
    await userEvent.click(screen.getByRole('button', { name: 'Retry outline citations' }));
    await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
    expect(mocks.outlineEvidence).toHaveBeenCalledTimes(2);
  });

  it('shows model progress, cancels pending generation, and retains inputs for a fresh retry', async () => {
    const user = userEvent.setup();
    mocks.list.mockResolvedValue(ok([]));
    let finish!: (value: ReturnType<typeof fail>) => void;
    let update!: (value: LearningOutlineProgressDto) => void;
    mocks.generate.mockImplementation((_request, options) => {
      update = options.onProgress;
      return new Promise((resolve) => { finish = resolve; });
    });
    mocks.cancel.mockImplementation(async () => { finish(fail('Course generation cancelled. Your inputs are kept.')); return ok(true); });
    show('/studio?new=1');
    await user.type(await screen.findByLabelText('Your goal'), 'Learn Rust ownership');
    await user.click(screen.getByRole('radio', { name: /Deep dive/ }));
    await user.click(screen.getByRole('button', { name: 'Create outline' }));
    const first = mocks.generate.mock.calls[0][1].requestId;
    await act(async () => update({ stage: 'reviewing', elapsedSeconds: 180, stageSeconds: 20, responseCharacters: 500, modelName: 'Test model' }));
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Reviewing the teaching plan'));
    expect(screen.getByText(/500 characters received/)).toBeVisible();
    expect(screen.getByRole('button', { name: 'Cancel generation' })).toBeEnabled();
    await user.click(screen.getByRole('button', { name: 'Cancel generation' }));
    await waitFor(() => expect(screen.getByRole('button', { name: 'Create outline' })).toBeEnabled());
    expect(mocks.cancel).toHaveBeenCalledWith(first);
    expect(screen.getByLabelText('Your goal')).toHaveValue('Learn Rust ownership');
    expect(screen.getByRole('radio', { name: /Deep dive/ })).toBeChecked();
    const oldUpdate = update;
    await user.click(screen.getByRole('button', { name: 'Create outline' }));
    expect(mocks.generate.mock.calls[1][1].requestId).not.toBe(first);
    await act(async () => oldUpdate({ stage: 'repairing', elapsedSeconds: 200, stageSeconds: 0, responseCharacters: 0, modelName: 'Old model' }));
    expect(screen.getByRole('status')).toHaveTextContent('Starting your course');
    await act(async () => finish(fail('Course generation timed out while writing the outline. Your inputs are kept.')));
    expect(await screen.findByRole('alert')).toHaveTextContent('timed out while writing the outline');
    expect(screen.getByLabelText('Your goal')).toHaveValue('Learn Rust ownership');
  });

  it('opens the builder from the new route, generates a source-backed draft, accepts it, and prepares a lesson after browsing modules', async () => {
    const user = userEvent.setup();
    const draft = program();
    const active = program('active');
    const prepared = structuredClone(active);
    prepared.summary.revision = 2;
    prepared.modules[1].lessons[0] = lesson('lesson-3', 'Compare approaches', true);
    mocks.list.mockResolvedValue(ok([]));
    mocks.generate.mockResolvedValue(ok(draft));
    mocks.accept.mockResolvedValue(ok(active));
    mocks.prepare.mockResolvedValue(ok(prepared));
    mocks.prepareModule.mockResolvedValue(ok(active));
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.get.mockImplementation(async () => ok(draft));

    show('/studio?new=1');
    expect(await screen.findByRole('heading', { name: 'What would you like to learn?' })).toBeVisible();
    await user.type(screen.getByLabelText('Your goal'), 'Understand these ideas and put them to use');
    await user.click(screen.getByRole('button', { name: 'Add optional materials' }));
    await user.click(await screen.findByRole('checkbox', { name: /Field guide\.pdf/ }));
    await user.click(screen.getByRole('button', { name: 'Create outline' }));
    expect(await screen.findByRole('textbox', { name: 'Program title' })).toHaveValue('A thoughtful course');
    expect(mocks.generate).toHaveBeenCalledWith({ goal: 'Understand these ideas and put them to use', priorKnowledge: '', minutesPerSession: 30, documentIds: ['document-1'], sourceUrls: [], courseDepth: 'course' }, expect.objectContaining({ requestId: expect.any(String), onProgress: expect.any(Function) }));
    expect(screen.getByText('Draft outline')).toBeVisible();
    const moduleWorkspace = screen.getByRole('navigation', { name: 'Module workspace' });
    expect(within(moduleWorkspace).getByRole('tab', { name: /^Lessons$/ })).toBeVisible();
    expect(within(moduleWorkspace).getByRole('tab', { name: /^Sources$/ })).toBeVisible();
    expect(within(moduleWorkspace).getAllByRole('tab')).toHaveLength(2);
    expect(within(moduleWorkspace).queryByRole('menuitem', { name: /^Plan$/ })).not.toBeInTheDocument();
    expect(screen.queryByTestId('learning-plan-panel')).not.toBeInTheDocument();
    expect(mocks.plan).not.toHaveBeenCalled();
    expect(mocks.memory).not.toHaveBeenCalled();
    await user.clear(screen.getByRole('textbox', { name: 'Program title' }));
    await user.type(screen.getByRole('textbox', { name: 'Program title' }), 'My considered plan');
    expect(screen.getByText('Starting prepares module 1 now, and each next module while you study.')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Start this course' }));
    await waitFor(() => expect(mocks.accept).toHaveBeenCalledWith({ programId: 'program-1', expectedRevision: 0, title: 'My considered plan' }));
    await waitFor(() => expect(mocks.prepareModule).toHaveBeenCalledWith({ programId: 'program-1', moduleId: 'module-1', expectedRevision: 1 }));
    expect(mocks.prepareModule).toHaveBeenCalledTimes(1);
    expect(mocks.prepareAhead).not.toHaveBeenCalled();
    await user.click(screen.getByRole('combobox', { name: 'Module' }));
    await user.type(screen.getByRole('combobox', { name: 'Search module' }), 'Putting it');
    await user.click(screen.getByRole('option', { name: /Putting it together/ }));
    await user.click(screen.getByRole('button', { name: 'Module details' }));
    expect(screen.getByRole('dialog')).toHaveTextContent(/Putting it together gives the course/);
    await user.keyboard('{Escape}');
    expect(mocks.complete).not.toHaveBeenCalled();
    // The row is one line: the title is its own button, and the state sits beside it (§2.2).
    const compareCard = (await screen.findByRole('button', { name: /^Compare approaches/ })).closest('article');
    expect(compareCard).not.toBeNull();
    expect(within(compareCard as HTMLElement).getByText('Outline')).toBeVisible();
    const prepareButton = within(compareCard as HTMLElement).getByRole('button', { name: 'Prepare lesson' });
    await waitFor(() => expect(prepareButton).toBeEnabled());
    await user.click(prepareButton);
    await waitFor(() => expect(mocks.prepare).toHaveBeenCalledWith({ programId: 'program-1', lessonId: 'lesson-3', expectedRevision: 1 }));
    expect(screen.getByLabelText('Module')).toBeVisible();
  }, 15_000);

  it('opens a saved unresolved draft, repairs its findings, and only then allows acceptance', async () => {
    const user = userEvent.setup();
    const draft = program();
    draft.summary.revision = 4;
    draft.outlineReview = { status: 'needs_repair', repairPasses: 1, updatedAt: 0, contentHash: 'draft-hash', note: 'Draft and completed corrections saved.', citationsVerified: 0, citationsRemoved: 1, referencesGathered: 0, issues: [{ id: 'finding-1', path: '/modules/0/lessons/0', kind: 'plan', claim: 'The disputed claim', quote: 'A contradicting passage from the saved reference.', sourceId: source.id, message: 'The saved reference contradicts this objective.', attempts: 2, exhausted: true, searched: [] }] };
    const fixed = structuredClone(draft);
    fixed.summary.revision = 8;
    fixed.outlineReview = { ...draft.outlineReview, status: 'passed', issues: [], repairPasses: 2, contentHash: 'repaired-hash', note: 'Outline checks passed for this revision.' };
    mocks.list.mockResolvedValue(ok([summary(draft)]));
    let current = draft;
    mocks.get.mockImplementation(async () => ok(current));
    let finish!: () => void;
    mocks.repair.mockImplementation((_request, options) => new Promise((resolve) => {
      options.onProgress({ stage: 'repairing', programId: draft.summary.id, elapsedSeconds: 20, stageSeconds: 20, responseCharacters: 10, modelName: 'test' });
      finish = () => { current = fixed; resolve(ok(fixed)); };
    }));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    expect(await screen.findByText('Saved draft · 1 unresolved finding')).toBeVisible();
    expect(screen.getByText('A contradicting passage from the saved reference.')).toBeVisible();
    expect(screen.getByText(/Plan check/)).toBeVisible();
    expect(screen.getByText(/2 of 2 attempts used · automatic repair has stopped/)).toBeVisible();
    expect(screen.getByRole('button', { name: 'Start this course' })).toBeDisabled();
    expect(screen.getByText(/References were gathered from public searches planned for each subtopic/)).toBeVisible();
    expect(screen.queryByRole('checkbox', { name: /Search the web/ })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Repair remaining issues' }));
    expect(mocks.repair).toHaveBeenCalledWith({ programId: 'program-1', expectedRevision: 4 }, expect.objectContaining({ requestId: expect.any(String), onProgress: expect.any(Function) }));
    expect(await screen.findByText('Revising the course outline')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Start this course' })).toBeDisabled();
    // Leaving the workspace unmounts its repair hook, but the backend request
    // continues. Reopening must rejoin it instead of offering another repair.
    await user.click(screen.getByRole('button', { name: 'All programs' }));
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    expect(await screen.findByText('Revising the course outline')).toBeVisible();
    expect(screen.queryByRole('button', { name: 'Repair remaining issues' })).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Start this course' })).toBeDisabled();
    mocks.cancel.mockResolvedValue(ok(false));
    await user.click(screen.getByRole('button', { name: 'Cancel generation' }));
    expect(mocks.cancel).toHaveBeenCalledWith(mocks.repair.mock.calls[0][1].requestId);
    expect(mocks.repair).toHaveBeenCalledTimes(1);
    await act(async () => finish());
    expect(await screen.findByText('Outline checks passed')).toBeVisible();
    await waitFor(() => expect(screen.getByRole('button', { name: 'Start this course' })).toBeEnabled());
    expect(mocks.generate).not.toHaveBeenCalled();
  });

  it('lets the learner inspect the saved draft while initial review is still running', async () => {
    const user = userEvent.setup();
    const draft = program();
    draft.outlineReview = { status: 'unchecked', repairPasses: 0, updatedAt: 0, contentHash: 'draft', issues: [], note: 'Draft saved. Review has not completed.', citationsVerified: 0, citationsRemoved: 0, referencesGathered: 0 };
    mocks.list.mockResolvedValue(ok([summary(draft)]));
    mocks.get.mockResolvedValue(ok(draft));
    let update!: (value: LearningOutlineProgressDto) => void;
    let finish!: () => void;
    mocks.generate.mockImplementation((_request, options) => new Promise((resolve) => { update = options.onProgress; finish = () => resolve(ok(draft)); }));
    show('/studio?new=1');
    await user.type(await screen.findByLabelText('Your goal'), 'Learn biology');
    await user.click(screen.getByRole('button', { name: 'Create outline' }));
    await act(async () => update({ stage: 'reviewing', programId: draft.summary.id, elapsedSeconds: 120, stageSeconds: 10, responseCharacters: 0, modelName: 'test' }));
    await user.click(await screen.findByRole('button', { name: 'Inspect saved draft' }));
    expect(await screen.findByText('Saved draft · review incomplete')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Start this course' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Cancel generation' })).toBeVisible();
    await act(async () => finish());
  });

  it('a finished outline opens the new course without showing the builder again', async () => {
    const user = userEvent.setup();
    const draft = program();
    mocks.list.mockResolvedValue(ok([]));
    mocks.get.mockResolvedValue(ok(draft));
    const generation = deferred<ReturnType<typeof ok>>();
    mocks.generate.mockReturnValue(generation.promise);
    show('/studio?new=1');
    await user.type(await screen.findByLabelText('Your goal'), 'Learn biology');
    await user.click(screen.getByRole('button', { name: 'Create outline' }));
    mocks.list.mockReturnValue(new Promise(() => {}));
    await act(async () => generation.resolve(ok(draft)));
    expect(await screen.findByRole('textbox', { name: 'Program title' })).toHaveValue('A thoughtful course');
    expect(screen.queryByRole('button', { name: 'Create outline' })).not.toBeInTheDocument();
  });

  it('a generation that finishes after the learner left the builder leaves them where they are', async () => {
    const user = userEvent.setup();
    const earlier = program();
    earlier.summary.id = 'program-0';
    earlier.summary.title = 'Earlier draft';
    const made = program();
    mocks.list.mockResolvedValue(ok([summary(earlier)]));
    mocks.get.mockImplementation(async (id: string) => ok(id === 'program-0' ? earlier : made));
    let update!: (value: LearningOutlineProgressDto) => void;
    const generation = deferred<ReturnType<typeof ok>>();
    mocks.generate.mockImplementation((_request, options) => { update = options.onProgress; return generation.promise; });
    show('/studio?new=1');
    await user.type(await screen.findByLabelText('Your goal'), 'Learn biology');
    await user.click(screen.getByRole('button', { name: 'Create outline' }));
    await act(async () => update({ stage: 'reviewing', programId: 'program-1', elapsedSeconds: 120, stageSeconds: 10, responseCharacters: 0, modelName: 'test' }));
    await user.click(await screen.findByRole('button', { name: 'Inspect saved draft' }));
    expect(await screen.findByRole('textbox', { name: 'Program title' })).toHaveValue('A thoughtful course');
    await user.click(screen.getByRole('button', { name: /All programs/ }));
    await user.click(await screen.findByRole('button', { name: /Earlier draft/ }));
    expect(await screen.findByRole('textbox', { name: 'Program title' })).toHaveValue('Earlier draft');
    await act(async () => generation.resolve(ok(made)));
    await waitFor(() => expect(readDraft(programBuilderDraftKeys.goal)).toBe(''));
    expect(screen.getByRole('textbox', { name: 'Program title' })).toHaveValue('Earlier draft');
  });

  it('keeps active preparation visible and lets the learner complete other ready lessons', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    const completed = structuredClone(active);
    completed.summary.revision += 1;
    completed.summary.completedLessons = 1;
    completed.modules[0].lessons[0].completed = true;
    const running: LearningGenerationJob = {
      id: 'running-job', programId: active.summary.id, operationId: 'preparation', kind: 'lesson_preparation',
      payloadSha256: 'fixture', baseRevisionNumber: 1, status: 'running', progressCompleted: 0,
      activity: null, progressTotal: 1, progressMessage: 'Checking saved evidence for another lesson',
      resultId: null, error: null, retryOfJobId: null, createdAt: Date.now() - 60_000,
      startedAt: Date.now() - 60_000, finishedAt: null,
    };
    mocks.plan.mockResolvedValue(ok({ jobs: [{ ...running, id: 'newer-stopped-job', status: 'failed', createdAt: Date.now(), progressMessage: 'Stopped attempt' }, running] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.complete.mockImplementation(async () => {
      mocks.get.mockResolvedValue(ok(completed));
      return ok(completed);
    });
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    const preparation = await screen.findByRole('region', { name: 'Lesson preparation' });
    await user.click(within(preparation).getByRole('button', { name: 'Details' }));
    expect(within(preparation).getByText('Checking saved evidence for another lesson')).toBeVisible();
    const finish = screen.getByRole('button', { name: 'Mark lesson complete' });
    expect(finish).toBeEnabled();
    await user.click(finish);
    await waitFor(() => expect(mocks.complete).toHaveBeenCalledWith({ programId: active.summary.id, lessonId: 'lesson-1', expectedRevision: 1 }));
    expect(await screen.findByRole('button', { name: 'Marked complete' })).toBeDisabled();
    expect(within(preparation).getByText('Checking saved evidence for another lesson')).toBeVisible();
    expect(mocks.prepare).not.toHaveBeenCalled();
  });

  it('prepares every lesson of a module from the module header', async () => {
    const user = userEvent.setup();
    const active = program('active');
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.prepareModule.mockResolvedValue(ok(active));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(await screen.findByRole('button', { name: 'Prepare all lessons' }));
    await waitFor(() => expect(mocks.prepareModule).toHaveBeenCalledWith({ programId: 'program-1', moduleId: 'module-1', expectedRevision: 1 }));
    expect(mocks.prepare).not.toHaveBeenCalled();
  });

  it('asks to prepare ahead of a lesson that opens prepared, and not of one that is not', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await waitFor(() => expect(mocks.prepareAhead).toHaveBeenCalledWith({ programId: 'program-1', lessonId: 'lesson-1' }));
    expect(mocks.prepareAhead).toHaveBeenCalledTimes(1);
    await user.click(await screen.findByRole('button', { name: /^Read a worked example/ }));
    expect(await screen.findByRole('button', { name: 'Prepare lesson' })).toBeVisible();
    expect(mocks.prepareAhead).toHaveBeenCalledTimes(1);
    expect(mocks.prepareModule).not.toHaveBeenCalled();
  });

  it('does not prepare ahead while no lesson is prepared', async () => {
    const user = userEvent.setup();
    const active = program('active');
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(await screen.findByRole('button', { name: /^Read a worked example/ }));
    expect(await screen.findAllByRole('button', { name: 'Prepare lesson' })).not.toHaveLength(0);
    expect(mocks.prepareAhead).not.toHaveBeenCalled();
  });

  it('never prepares ahead of a draft course', async () => {
    const user = userEvent.setup();
    const draft = program('draft', true);
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(draft)]));
    mocks.get.mockResolvedValue(ok(draft));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    expect(await screen.findByRole('button', { name: 'Start this course' })).toBeVisible();
    expect(mocks.prepareAhead).not.toHaveBeenCalled();
  });

  it('shows why preparing a module failed', async () => {
    const user = userEvent.setup();
    const active = program('active');
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.prepareModule.mockResolvedValue(fail('The module could not be queued.'));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(await screen.findByRole('button', { name: 'Prepare all lessons' }));
    await waitFor(() => expect(screen.getAllByRole('alert').some((alert) => alert.textContent?.includes('The module could not be queued.'))).toBe(true));
  });

  it('shows why preparing ahead failed', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.prepareAhead.mockResolvedValue(fail('The next lessons could not be queued.'));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await waitFor(() => expect(screen.getAllByRole('alert').some((alert) => alert.textContent?.includes('The next lessons could not be queued.'))).toBe(true));
  });

  it('drops a module preparation error once a single lesson is prepared', async () => {
    const user = userEvent.setup();
    const active = program('active');
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.prepareModule.mockResolvedValue(fail('The module could not be queued.'));
    mocks.prepare.mockResolvedValue(ok(active));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(await screen.findByRole('button', { name: 'Prepare all lessons' }));
    await waitFor(() => expect(screen.getAllByRole('alert').some((alert) => alert.textContent?.includes('The module could not be queued.'))).toBe(true));
    await user.click(await screen.findByRole('button', { name: /^Read a worked example/ }));
    const card = screen.getByRole('button', { name: /^Read a worked example/ }).closest('article') as HTMLElement;
    await user.click(await within(card).findByRole('button', { name: 'Prepare lesson' }));
    await waitFor(() => expect(mocks.prepare).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.queryAllByRole('alert').some((alert) => alert.textContent?.includes('The module could not be queued.'))).toBe(false));
  });

  it('shows no preparation error of another course', async () => {
    const user = userEvent.setup();
    const first = program('active', true);
    const second = imported(first, 'program-2', 'Another course');
    mocks.plan.mockResolvedValue(ok({ jobs: [] }));
    mocks.list.mockResolvedValue(ok([summary(first), summary(second)]));
    mocks.get.mockImplementation(async (id: string) => ok(id === 'program-2' ? second : first));
    mocks.prepareAhead.mockResolvedValue(fail('The next lessons could not be queued.'));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await waitFor(() => expect(screen.getAllByRole('alert').some((alert) => alert.textContent?.includes('The next lessons could not be queued.'))).toBe(true));
    await user.click(screen.getByRole('button', { name: 'All programs' }));
    await user.click(await screen.findByRole('button', { name: /Another course/ }));
    expect(await screen.findByRole('heading', { level: 1, name: 'Another course' })).toBeVisible();
    expect(screen.queryAllByRole('alert').some((alert) => alert.textContent?.includes('The next lessons could not be queued.'))).toBe(false);
  });

  it('lets the learner prepare another lesson while one is being prepared', async () => {
    const user = userEvent.setup();
    const active = program('active');
    const running: LearningGenerationJob = {
      id: 'running-job', programId: active.summary.id, operationId: 'preparation', kind: 'lesson_preparation',
      payloadSha256: 'fixture', baseRevisionNumber: 1, status: 'running', progressCompleted: 0,
      activity: null, progressTotal: 1, progressMessage: 'Checking saved evidence',
      lessonIds: ['lesson-1'], resultId: null, error: null, retryOfJobId: null, createdAt: Date.now() - 60_000,
      startedAt: Date.now() - 60_000, finishedAt: null,
    };
    mocks.plan.mockResolvedValue(ok({ jobs: [running] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.prepare.mockResolvedValue(ok(active));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(await screen.findByRole('button', { name: /^Read a worked example/ }));
    const card = screen.getByRole('button', { name: /^Read a worked example/ }).closest('article') as HTMLElement;
    const prepare = await within(card).findByRole('button', { name: 'Prepare lesson' });
    expect(prepare).toBeEnabled();
    await user.click(prepare);
    await waitFor(() => expect(mocks.prepare).toHaveBeenCalledWith({ programId: 'program-1', lessonId: 'lesson-2', expectedRevision: 1 }));
  });

  it('shows preparation as one line on other tabs, with View returning to the status and its Details on Lessons', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    const running: LearningGenerationJob = {
      id: 'running-job', programId: active.summary.id, operationId: 'preparation', kind: 'lesson_preparation',
      payloadSha256: 'fixture', baseRevisionNumber: 1, status: 'running', progressCompleted: 0,
      activity: {
        phase: 'evidence', phaseStartedAt: Date.now() - 60_000, lastActivityAt: Date.now() - 1_000,
        lastCheckpointAt: null, lessonTitle: 'Reading field notes', modelName: 'Test model',
        modelRunning: true, responseCharacters: 0, modelAttempt: 1, verificationPass: 1,
        checksCompleted: 0, checksTotal: 0, checksReused: 0, newReferences: null, claims: null,
        recentSteps: [],
      },
      progressTotal: 1, progressMessage: 'Checking saved evidence',
      resultId: null, error: null, retryOfJobId: null, createdAt: Date.now() - 60_000,
      startedAt: Date.now() - 60_000, finishedAt: null,
    };
    mocks.plan.mockResolvedValue(ok({ jobs: [running] }));
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    const status = await screen.findByRole('region', { name: 'Lesson preparation' });
    expect(within(status).getByRole('button', { name: 'Details' })).toBeVisible();

    await user.click(screen.getByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Plan' }));
    expect(await screen.findByTestId('plan-panel')).toBeVisible();
    const line = screen.getByRole('region', { name: 'Lesson preparation' });
    expect(within(line).getByRole('status')).toHaveTextContent('Preparing lesson: Reading field notes · Verifying factual statements');
    expect(within(line).queryByRole('button', { name: 'Details' })).not.toBeInTheDocument();

    await user.click(within(line).getByRole('button', { name: 'View' }));
    await waitFor(() => expect(within(screen.getByRole('region', { name: 'Lesson preparation' })).getByRole('button', { name: 'Details' })).toBeVisible());
    expect(screen.getAllByRole('region', { name: 'Lesson preparation' })).toHaveLength(1);
  });

  it('opens Quizzes as a primary tab and starts a lesson quiz from its row', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    const started = quizForm({ items: [formItem('single_choice', { prompt: 'Which principle applies?', options: ['First principle', 'Second principle'] })] });
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.startQuiz.mockResolvedValue(ok(started));
    mocks.form.mockResolvedValue(ok(started));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(within(screen.getByRole('tablist', { name: 'Program workspace' })).getByRole('tab', { name: 'Quizzes' }));
    expect(await screen.findByRole('heading', { name: 'Check what stuck, whenever you like' })).toBeVisible();
    expect(screen.getByText('Questions not prepared yet')).toBeVisible();
    await user.click(screen.getAllByRole('button', { name: /Start quiz/ })[0]);
    await waitFor(() => expect(mocks.startQuiz).toHaveBeenCalledWith(expect.objectContaining({ programId: 'program-1', scope: { kind: 'lesson', id: 'lesson-1' }, mode: 'graded', retakeOfFormId: null })));
    expect(await screen.findByText('Which principle applies?')).toBeVisible();
    expect(screen.getByRole('radio', { name: /First principle/ })).toBeVisible();
  });

  it('keeps a practical session mounted when switching workspace groups', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.plan.mockResolvedValue(ok({ programId: 'program-1', blocks: [] }));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    const mainNav = screen.getByRole('tablist', { name: 'Program workspace' });
    expect(within(mainNav).getAllByRole('tab')).toHaveLength(7);
    expect(within(mainNav).getByRole('tab', { name: 'Tutor' })).toBeVisible();
    await user.click(within(mainNav).getByRole('tab', { name: 'Practice' }));
    await openLab(user);
    const lab = screen.getByRole('textbox', { name: 'Lab scratchpad' });
    await user.type(lab, 'keep this work');
    expect(screen.getByLabelText('Lesson context')).toHaveValue('lesson-1');
    await user.click(screen.getByLabelText('Lesson context'));
    await user.click(screen.getByRole('option', { name: /No lesson selected/ }));
    await waitFor(() => expect(screen.getByLabelText('Lesson context')).toHaveValue(''));
    expect(screen.getByText('No lesson selected')).toBeVisible();
    await user.click(screen.getByLabelText('Lesson context'));
    await user.click(screen.getByRole('option', { name: /Start with the idea/ }));
    await waitFor(() => expect(screen.getByLabelText('Lesson context')).toHaveValue('lesson-1'));
    await user.click(within(mainNav).getByRole('tab', { name: 'Recall' }));
    await user.click(within(mainNav).getByRole('tab', { name: 'Practice' }));
    await openLab(user);
    expect(screen.getByRole('textbox', { name: 'Lab scratchpad' })).toHaveValue('keep this work');
  }, 15_000);

  it('exposes More as a keyboard menu and focuses the chosen panel', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.plan.mockResolvedValue(ok({ programId: 'program-1', blocks: [] }));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));

    const more = screen.getByRole('button', { name: 'More' });
    await user.click(more);
    expect(screen.getByRole('menuitem', { name: 'Plan' })).toHaveFocus();
    await user.keyboard('{Escape}');
    expect(more).toHaveFocus();
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    await user.click(more);
    await user.click(screen.getByRole('menuitem', { name: 'Plan' }));
    await waitFor(() => expect(more).toHaveAttribute('aria-current', 'page'));
    await waitFor(() => expect(screen.getByRole('tabpanel', { name: 'Plan' })).toHaveFocus());
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
  });

  it('keeps the chosen lesson context when the save-before-switch step is delayed', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    let resolveFlush!: (result: boolean) => void;
    mocks.flush.mockImplementationOnce(() => new Promise<boolean>((resolve) => { resolveFlush = resolve; }));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    const lessonSelect = screen.getByLabelText('Lesson context');
    await user.click(lessonSelect);
    await user.click(screen.getByRole('option', { name: /Read a worked example/ }));
    expect(lessonSelect).toBeDisabled();
    resolveFlush(true);
    await waitFor(() => expect(lessonSelect).toHaveValue('lesson-2'));
  });

  it('resets retained editors after a same-program import', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.plan.mockResolvedValue(ok({ programId: 'program-1', blocks: [] }));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(screen.getByRole('tab', { name: 'Practice' }));
    await openLab(user);
    await user.type(screen.getByRole('textbox', { name: 'Lab scratchpad' }), 'before import');
    await user.click(screen.getByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Import & export' }));
    await user.click(screen.getByRole('button', { name: 'Complete test replacement' }));
    await user.click(screen.getByRole('tab', { name: 'Practice' }));
    await openLab(user);
    expect(screen.getByRole('textbox', { name: 'Lab scratchpad' })).toHaveValue('');
  });

  it('opens the copy an import creates from inside another course', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    const copy = imported(active, 'copy', 'A thoughtful course (copy)');
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockImplementation(async (id: string) => ok(id === 'copy' ? copy : active));
    mocks.plan.mockResolvedValue(ok({ programId: 'program-1', blocks: [] }));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(screen.getByRole('button', { name: 'More' }));
    await user.click(screen.getByRole('menuitem', { name: 'Import & export' }));
    await user.click(screen.getByRole('button', { name: 'Complete test copy' }));
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('copy'));
    expect(await screen.findByRole('heading', { level: 1, name: 'A thoughtful course (copy)' })).toBeVisible();
    expect(screen.getByLabelText('Lesson context')).toHaveValue('lesson-3');
    expect(screen.queryByRole('button', { name: 'Complete test copy' })).not.toBeInTheDocument();
  });

  it('imports a course from the program list and lands on it at the lesson it left off', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    const moved = imported(active, 'imported-1', 'Moved from my laptop');
    mocks.list.mockResolvedValueOnce(ok([summary(active)])).mockResolvedValue(ok([summary(active), summary(moved)]));
    mocks.get.mockImplementation(async (id: string) => ok(id === 'imported-1' ? moved : active));
    mocks.plan.mockResolvedValue(ok({ programId: 'imported-1', blocks: [] }));
    show();
    await user.click(await screen.findByRole('button', { name: 'Import a course…' }));
    expect(screen.queryByRole('button', { name: /A thoughtful course/ })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Complete test import' }));
    await waitFor(() => expect(mocks.get).toHaveBeenCalledWith('imported-1'));
    expect(await screen.findByRole('heading', { level: 1, name: 'Moved from my laptop' })).toBeVisible();
    expect(screen.getByLabelText('Lesson context')).toHaveValue('lesson-3');
    await waitFor(() => expect(mocks.list).toHaveBeenCalledTimes(2));
  });

  it('offers import beside the first program on an empty list and opens export-all in place of the list', async () => {
    const user = userEvent.setup();
    mocks.list.mockResolvedValue(ok([]));
    show();
    await user.click(await screen.findByRole('button', { name: 'Import a course' }));
    expect(screen.getByRole('button', { name: 'Complete test import' })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'All programs' }));
    expect(await screen.findByRole('button', { name: /Build your first program/ })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Export all courses…' }));
    expect(screen.getByRole('heading', { name: 'Export all courses' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Choose folder and export' })).toBeEnabled();
    await user.click(screen.getByRole('button', { name: 'All programs' }));
    expect(await screen.findByRole('button', { name: 'Import a course…' })).toBeVisible();
  });

  it('allows leaving export-all while exporting and keeps its status until results arrive', async () => {
    const user = userEvent.setup();
    const exporting = deferred<{ ok: true; data: ExportAllLearningPacksResultDto }>();
    mocks.list.mockResolvedValue(ok([]));
    mocks.exportAll.mockReturnValueOnce(exporting.promise);
    show();
    await user.click(await screen.findByRole('button', { name: 'Export all courses…' }));
    await user.click(screen.getByRole('button', { name: 'Choose folder and export' }));
    expect(await screen.findByRole('button', { name: 'Exporting courses…' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'All programs' })).toBeEnabled();
    await act(async () => { exporting.resolve(ok({ outcome: 'exported', destinationDir: '/Volumes/USB', exported: [{ programId: 'program-1', title: 'A thoughtful course', path: '/Volumes/USB/A thoughtful course.lattice-learning' }], failed: [] })); });
    expect(await screen.findByText(/Exported 1 of 1 course to/)).toBeVisible();
    expect(screen.getByRole('button', { name: 'All programs' })).toBeEnabled();
  });

  it('allows opening another task from the activity panel during export-all and surfaces completion in background', async () => {
    const user = userEvent.setup();
    const exporting = deferred<{ ok: true; data: ExportAllLearningPacksResultDto }>();
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.exportAll.mockReturnValueOnce(exporting.promise);
    show();
    await user.click(await screen.findByRole('button', { name: 'Export all courses…' }));
    await user.click(screen.getByRole('button', { name: 'Choose folder and export' }));
    expect(await screen.findByRole('button', { name: 'Exporting courses…' })).toBeDisabled();
    act(() => activityClient.setQueryData<StudyActivity[]>(STUDY_ACTIVITY_KEY, [{
      id: 'activity', command: 'generate_learning_practical_activity', title: 'Building your practical activity',
      detail: 'Waiting for the model', involves: ['Prepare an exercise'], status: 'pending', startedAt: Date.now(),
      destination: { programId: active.summary.id, tab: 'practical', lessonId: 'lesson-2' },
    }]));
    await user.click(await screen.findByRole('button', { name: 'Open task' }));
    expect(await screen.findByRole('textbox', { name: 'Lab scratchpad' })).toBeVisible();

    await act(async () => { exporting.resolve(ok({ outcome: 'exported', destinationDir: '/Volumes/USB', exported: [{ programId: active.summary.id, title: 'A thoughtful course', path: '/Volumes/USB/A thoughtful course.lattice-learning' }], failed: [] })); });
    await user.click(screen.getByRole('button', { name: 'All programs' }));
    const banner = await screen.findByRole('region', { name: 'Course export status' });
    expect(banner).toHaveTextContent('Exported 1 of 1 course to /Volumes/USB.');
  });

  it('gives a draft course an Import & export menu so it can be exported', async () => {
    const user = userEvent.setup();
    const draft = program('draft');
    mocks.list.mockResolvedValue(ok([summary(draft)]));
    mocks.get.mockResolvedValue(ok(draft));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(screen.getByRole('button', { name: 'More' }));
    const items = within(screen.getByRole('menu')).getAllByRole('menuitem');
    expect(items.map((item) => item.textContent)).toEqual(['Import & export']);
    await user.click(items[0]);
    expect(await screen.findByRole('button', { name: 'Complete test replacement' })).toBeVisible();
  });

  it('opens Canvas from More only after saves succeed and keeps the current section when a save fails', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    const more = screen.getByRole('button', { name: 'More' });
    await user.click(more);
    await user.click(screen.getByRole('menuitem', { name: 'Canvas' }));
    expect(await screen.findByTestId('canvas-panel')).toBeVisible();
    expect(more).toHaveAttribute('aria-current', 'page');
    await waitFor(() => expect(screen.getByRole('tabpanel', { name: 'Canvas' })).toHaveFocus());

    await user.click(more);
    mocks.flush.mockResolvedValueOnce(false);
    await user.click(screen.getByRole('menuitem', { name: 'Plan' }));
    expect(screen.getByTestId('canvas-panel')).toBeVisible();
    expect(screen.queryByTestId('plan-panel')).not.toBeInTheDocument();
    expect(more).toHaveAttribute('aria-current', 'page');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
  });

  it('opens an activity’s lesson and section only after pending edits are saved', async () => {
    const user = userEvent.setup();
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));
    mocks.plan.mockResolvedValue(ok({ programId: active.summary.id, jobs: [] }));
    show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    act(() => activityClient.setQueryData<StudyActivity[]>(STUDY_ACTIVITY_KEY, [{
      id: 'activity', command: 'generate_learning_practical_activity', title: 'Building your practical activity',
      detail: 'Waiting for the model', involves: ['Prepare an exercise'], status: 'pending', startedAt: Date.now(),
      destination: { programId: active.summary.id, tab: 'practical', lessonId: 'lesson-2' },
    }]));
    mocks.flush.mockResolvedValueOnce(false);
    await user.click(await screen.findByRole('button', { name: 'Open task' }));
    expect(await screen.findByText(/Could not save before opening this task/)).toBeVisible();
    expect(screen.queryByRole('textbox', { name: 'Lab scratchpad' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: /Expand activity/ }));
    await user.click(screen.getByRole('button', { name: 'Open task' }));
    expect(await screen.findByRole('textbox', { name: 'Lab scratchpad' })).toBeVisible();
    expect(screen.getByLabelText('Lesson context')).toHaveValue('lesson-2');
  });

  it('shows a recoverable program-list error and retries the load', async () => {
    const user = userEvent.setup();
    const active = program('active');
    mocks.list.mockResolvedValueOnce(fail('Database unavailable')).mockResolvedValueOnce(ok([summary(active)]));
    show();
    expect(await screen.findByRole('heading', { name: 'Programs are unavailable' })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByRole('button', { name: /A thoughtful course/ })).toBeVisible();
    expect(mocks.list).toHaveBeenCalledTimes(2);
  });

  it('lists flashcard decks below programs and opens one by its deck link', async () => {
    const user = userEvent.setup();
    mocks.list.mockResolvedValue(ok([]));
    const deck = { id: 'deck-1', title: 'Cell biology', focus: 'mitochondria', studyGoal: '', modelName: 'test', createdAt: 0, cards: [] };
    mocks.decks.mockResolvedValue(ok([{ ...deck, cardCount: 3, dueCount: 1, quizAttempts: 0, quizCorrect: 0 }]));
    mocks.deck.mockResolvedValue(ok(deck));
    show();
    expect(await screen.findByRole('heading', { name: 'Flashcards' })).toBeVisible();
    await user.click(await screen.findByRole('button', { name: /Cell biology/ }));
    expect(await screen.findByRole('heading', { name: 'Cell biology' })).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Studio' }));
    expect(await screen.findByRole('heading', { name: 'Flashcards' })).toBeVisible();
  });

  it('opens a deck straight from a /studio?deck= link', async () => {
    mocks.list.mockResolvedValue(ok([]));
    mocks.deck.mockResolvedValue(ok({ id: 'deck-1', title: 'Cell biology', focus: '', studyGoal: '', modelName: 'test', createdAt: 0, cards: [] }));
    show('/studio?deck=deck-1');
    expect(await screen.findByRole('heading', { name: 'Cell biology' })).toBeVisible();
    expect(mocks.deck).toHaveBeenCalledWith('deck-1');
  });

  describe('the review drills link', () => {
    const search = () => screen.getByTestId('search').textContent;
    const course = (id: string, status: 'draft' | 'active' = 'active'): LearningProgramDto => {
      const base = program(status);
      return { ...base, summary: { ...base.summary, id, title: `Course ${id}` } } as LearningProgramDto;
    };
    const offer = (...courses: LearningProgramDto[]) => {
      mocks.list.mockResolvedValue(ok(courses.map(summary)));
      mocks.get.mockImplementation(async (id: string) => ok(courses.find((value) => value.summary.id === id)));
    };

    it('opens the course opened last at Review drills, and leaves the address', async () => {
      offer(course('program-1'), course('program-2'));
      localStorage.setItem('lattice.studio.lastCourse', 'program-2');
      show('/studio?drills=open');
      expect(await screen.findByText('Review drills of program-2')).toBeVisible();
      expect(screen.getByRole('tab', { name: 'Review drills' })).toHaveAttribute('aria-selected', 'true');
      await waitFor(() => expect(search()).toBe(''));
    });

    it('opens the first active course when none was opened before', async () => {
      offer(course('program-0', 'draft'), course('program-1'), course('program-2'));
      show('/studio?drills=open');
      expect(await screen.findByText('Review drills of program-1')).toBeVisible();
      await waitFor(() => expect(search()).toBe(''));
    });

    it('opens the first active course when the one opened last is gone', async () => {
      offer(course('program-1'), course('program-2'));
      localStorage.setItem('lattice.studio.lastCourse', 'deleted');
      show('/studio?drills=open');
      expect(await screen.findByText('Review drills of program-1')).toBeVisible();
    });

    it('opens the first active course when the one opened last is still a draft', async () => {
      offer(course('program-1'), course('program-2', 'draft'));
      localStorage.setItem('lattice.studio.lastCourse', 'program-2');
      show('/studio?drills=open');
      expect(await screen.findByText('Review drills of program-1')).toBeVisible();
    });

    it('stays on the library, with the address cleared, when no course is active', async () => {
      offer(course('program-1', 'draft'));
      show('/studio?drills=open');
      expect(await screen.findByRole('heading', { name: 'Flashcards' })).toBeVisible();
      await waitFor(() => expect(search()).toBe(''));
      expect(screen.queryByText(/Review drills of/)).not.toBeInTheDocument();
    });

    it('does not offer drills in the library any more', async () => {
      mocks.list.mockResolvedValue(ok([]));
      show();
      expect(await screen.findByRole('heading', { name: 'Flashcards' })).toBeVisible();
      expect(screen.queryByRole('heading', { name: 'Review drills' })).not.toBeInTheDocument();
      expect(screen.queryByRole('button', { name: 'Start a drill' })).not.toBeInTheDocument();
    });

    it('is remembered from the course opened', async () => {
      const user = userEvent.setup();
      offer(course('program-1'), course('program-2'));
      show();
      await user.click(await screen.findByRole('button', { name: /Course program-2/ }));
      await screen.findByRole('tablist', { name: 'Program workspace' });
      expect(localStorage.getItem('lattice.studio.lastCourse')).toBe('program-2');
    });
  });

  it('opens export-all and import screens via ?screen= deep-links and from StudyActivityPanel View result', async () => {
    const user = userEvent.setup();
    mocks.list.mockResolvedValue(ok([]));
    show('/studio?screen=export-all');
    expect(await screen.findByRole('heading', { name: 'Export all courses' })).toBeVisible();
    await waitFor(() => expect(screen.getByTestId('search').textContent).toBe(''));

    await user.click(screen.getByRole('button', { name: 'All programs' }));
    expect(await screen.findByRole('heading', { name: 'Your programs' })).toBeVisible();

    act(() => activityClient.setQueryData<StudyActivity[]>(STUDY_ACTIVITY_KEY, [{
      id: 'export-all-activity',
      command: 'export_all_learning_packs',
      title: 'Exporting all your courses',
      detail: 'Exporting courses',
      involves: ['Choose a folder'],
      status: 'completed',
      startedAt: Date.now() - 2000,
      finishedAt: Date.now(),
      destination: { tab: 'portability', screen: 'export-all' },
    }]));
    await user.click(await screen.findByRole('button', { name: 'View result' }));
    expect(await screen.findByRole('heading', { name: 'Export all courses' })).toBeVisible();
  });

  it('opens import via ?screen=import and allows All programs while exporting all', async () => {
    const user = userEvent.setup();
    mocks.list.mockResolvedValue(ok([]));
    act(() => {
      usePortabilityRunStore.setState((s) => ({
        exportAll: { ...s.exportAll, pending: true },
      }));
    });
    show('/studio?screen=import');
    expect(await screen.findByRole('button', { name: 'Complete test import' })).toBeVisible();
    const back = screen.getByRole('button', { name: 'All programs' });
    expect(back).toBeEnabled();
    await user.click(back);
    expect(await screen.findByRole('region', { name: 'Course export status' })).toHaveTextContent('Exporting all courses…');
    await user.click(screen.getByRole('button', { name: 'View export' }));
    expect(await screen.findByRole('heading', { name: 'Export all courses' })).toBeVisible();
  });

  it('surfaces a completed portability banner on ProgramLibrary when exportAll finishes while away', async () => {
    const user = userEvent.setup();
    const exporting = deferred<{ ok: true; data: ExportAllLearningPacksResultDto }>();
    mocks.list.mockResolvedValue(ok([]));
    mocks.exportAll.mockReturnValueOnce(exporting.promise);
    const view = show('/studio?screen=export-all');
    await user.click(await screen.findByRole('button', { name: 'Choose folder and export' }));
    expect(screen.getByRole('button', { name: 'Exporting courses…' })).toBeDisabled();
    view.unmount();

    await act(async () => {
      exporting.resolve(ok({
        outcome: 'exported',
        destinationDir: '/Volumes/USB',
        exported: [{ programId: 'p1', title: 'Course One', path: '/Volumes/USB/Course One.lattice-learning' }],
        failed: [],
      }));
    });

    show('/studio');
    const banner = await screen.findByRole('region', { name: 'Course export status' });
    expect(banner).toHaveTextContent('Exported 1 of 1 course to /Volumes/USB.');
    await user.click(within(banner).getByRole('button', { name: 'View export' }));
    expect(await screen.findByRole('heading', { name: 'Export all courses' })).toBeVisible();
    expect(screen.getByRole('status')).toHaveTextContent('Exported 1 of 1 course to /Volumes/USB.');
  });

  it('still prepares Module 1 after Start this course even if LearningStudioPage unmounts before accept resolves', async () => {
    const user = userEvent.setup();
    const draft = program('draft');
    const accepting = deferred<{ ok: true; data: LearningProgramDto }>();
    mocks.list.mockResolvedValue(ok([summary(draft)]));
    mocks.get.mockResolvedValue(ok(draft));
    mocks.accept.mockReturnValueOnce(accepting.promise);
    mocks.prepareModule.mockResolvedValueOnce(ok({ id: 'job-m1' }));

    const view = show();
    await user.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
    await user.click(await screen.findByRole('button', { name: 'Start this course' }));
    expect(mocks.accept).toHaveBeenCalledTimes(1);

    // Navigate away right after clicking Start this course.
    view.unmount();

    await act(async () => {
      accepting.resolve(ok(program('active')));
    });

    await waitFor(() => expect(mocks.prepareModule).toHaveBeenCalledWith({
      programId: 'program-1',
      moduleId: 'module-1',
      expectedRevision: 1,
    }));
  });

  it('exits an open course back to ProgramLibrary and scrolls to flashcards for ?section=flashcards', async () => {
    const scrollSpy = vi.fn();
    Element.prototype.scrollIntoView = scrollSpy;
    try {
      const current = program('active', true);
      mocks.list.mockResolvedValue(ok([summary(current)]));
      mocks.get.mockResolvedValue(ok(current));

      const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: Infinity }, mutations: { retry: false } } });
      const router = createMemoryRouter(
        [{ path: '/studio', element: <><LearningStudioPage /><Where /></> }],
        { initialEntries: ['/studio'] },
      );
      render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>);

      await userEvent.click(await screen.findByRole('button', { name: /A thoughtful course/ }));
      expect(await screen.findByRole('heading', { name: 'A thoughtful course' })).toBeVisible();

      await act(async () => {
        await router.navigate('/studio?section=flashcards');
      });

      expect(await screen.findByRole('button', { name: /A thoughtful course/ })).toBeVisible();
      await waitFor(() => expect(scrollSpy).toHaveBeenCalled());
      await waitFor(() => expect(screen.getByTestId('search')).toHaveTextContent(''));
    } finally {
      Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
    }
  });

  it('renders Learning Studio editorial landing without duplicating the continuing course', async () => {
    const active = program('active', true);
    mocks.list.mockResolvedValue(ok([summary(active)]));
    mocks.get.mockResolvedValue(ok(active));

    show();
    expect(await screen.findByRole('heading', { level: 1, name: 'Learning Studio' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'New course' })).toBeVisible();
    // Continuing course renders once as a featured row, never duplicated in both a hero and list.
    expect(await screen.findByText('A thoughtful course')).toBeVisible();
    expect(screen.getAllByText('A thoughtful course')).toHaveLength(1);
    expect(screen.getByText('Continue studying')).toBeVisible();
  });

  it('disables course-scoped guide actions when only draft courses exist and opens the active course sub-view when an active course exists', async () => {
    const user = userEvent.setup();
    const draft = program('draft');
    mocks.list.mockResolvedValue(ok([summary(draft)]));
    mocks.get.mockResolvedValue(ok(draft));

    const first = show();
    await user.click(await screen.findByRole('button', { name: 'How to learn so it lasts' }));
    expect(screen.getByRole('button', { name: 'Open the explanation workbench' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Open mixed review' })).toBeEnabled();
    first.unmount();

    const active = program('active', true);
    active.summary.id = 'active-1';
    active.summary.title = 'Active course';
    mocks.list.mockResolvedValue(ok([summary(draft), summary(active)]));
    mocks.get.mockImplementation(async (id: string) => ok(id === 'active-1' ? active : draft));
    mocks.plan.mockResolvedValue(ok({ programId: 'active-1', jobs: [] }));

    show();
    await screen.findByRole('button', { name: /Active course/ });
    await user.click(screen.getByRole('button', { name: 'How to learn so it lasts' }));
    await user.click(screen.getByRole('button', { name: 'Open the explanation workbench' }));
    expect(await screen.findByText(/The Feynman Technique · Teach a Beginner/i)).toBeVisible();
  });
});
