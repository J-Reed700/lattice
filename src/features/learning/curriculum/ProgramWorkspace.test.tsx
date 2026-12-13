import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { TooltipProvider } from '@/components/ui/tooltip';
import { learningPlanKey } from '@/features/learning/api/learningQueryKeys';
import { ProgramWorkspace } from '@/features/learning/curriculum/ProgramWorkspace';
import { review, unsupportedItem } from '@/features/learning/lessons/review/claimReviewTestData';
import { resetPortabilityRunStore, usePortabilityRunStore } from '@/features/learning/portability/portabilityRunStore';
import { PROGRAM_KIND_ID } from '@/features/learning/practice/kinds';
import { quizOverview } from '@/features/learning/quizzes/quizTestData';
import type { LearningGenerationJob, LearningLessonDto, LearningModuleDto, LearningProgramDto } from '@/lib/bindings';
import type { StudyDestination } from '@/lib/studyActivity';
import { ConversationSnapshotProvider } from '@/shared/conversations/conversationsStore';
import type { ConversationsState } from '@/shared/conversations/conversationsStore.types';

vi.mock('@/features/learning/tangents/ProgramTangents', () => ({
  ProgramTangents: ({ children }: { children: ReactNode }) => children,
  ProgramTangentsTrigger: () => null,
}));
vi.mock('@/features/learning/tangents/StudyTangentSelection', () => ({
  StudyTangentSelection: ({ children }: { children: ReactNode }) => children,
  SectionTangentBar: () => null,
}));
vi.mock('@/features/voice/hooks/useVoiceConversation', () => ({ useVoiceConversation: () => ({ phase: 'off', toggle: vi.fn() }) }));
vi.mock('@/features/learning/curriculum/CourseCoach', () => ({ CourseCoach: () => null }));
// The drills are tested with their own panel; here it only shows which course it is for and counts its mounts.
const drills = vi.hoisted(() => ({ mounts: 0 }));
vi.mock('@/features/learning/drills/CourseDrillsPanel', async () => {
  const { useEffect } = await import('react');
  return {
    CourseDrillsPanel: ({ programId }: { programId: string }) => {
      useEffect(() => {
        drills.mounts += 1;
      }, []);
      return <p>{`Review drills of ${programId}`}</p>;
    },
  };
});
// The Practice page's own data is tested with it; here the course teaches code and has nothing yet.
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
// The journey's own markup is tested with it; here it only hands the workspace a module or a lesson to open.
vi.mock('@/features/learning/curriculum/CourseSyllabus', () => ({
  CourseSyllabus: ({ program, onSelect, onSelectModule }: {
    program: LearningProgramDto;
    onSelect: (module: LearningModuleDto, lessonId: string) => void;
    onSelectModule: (module: LearningModuleDto) => void;
  }) => (
    <div role="group" aria-label="Course journey">
      {program.modules.map((module) => (
        <div key={module.id}>
          <button type="button" onClick={() => onSelectModule(module)}>{`Journey: ${module.title}`}</button>
          {module.lessons.map((lesson) => (
            <button key={lesson.id} type="button" onClick={() => onSelect(module, lesson.id)}>{`Journey: ${lesson.title}`}</button>
          ))}
        </div>
      ))}
    </div>
  ),
}));
vi.mock('@/features/reading/components/CitationVisibilityToggle', () => ({ CitationVisibilityToggle: () => null }));
vi.mock('@/features/learning/memory/MemoryPanels', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/features/learning/memory/MemoryPanels')>(),
  NotebookPanel: () => null,
}));

const api = vi.hoisted(() => ({ plan: vi.fn(), review: vi.fn(), cancel: vi.fn() }));
vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/api')>()), default: {
  getLearningPlan: api.plan,
  getLearningLessonClaimReview: api.review,
  cancelLearningGenerationJob: api.cancel,
  getLearningLessonEvidence: async () => ({ ok: true, data: null }),
  getLearningOutlineEvidence: async () => ({ ok: true, data: null }),
  getLearningMemory: async () => ({ ok: true, data: { dueCount: 0 } }),
  getLearningQuizOverview: async () => ({ ok: true, data: quizOverview({ quizzesPassed: 1 }) }),
  getLearningRecallWorkspace: async () => ({ ok: true, data: { programId: 'program-1', cards: [], duplicates: [], schedulerDisclosure: '' } }),
  getLearningSourceWorkspace: async () => ({ ok: true, data: { programId: 'program-1', sources: [] } }),
  courseIndexStatus: async () => ({ ok: true, data: { state: 'ready', mode: 'hybrid' } }),
  courseIndexOpen: async () => ({ ok: true, data: null }),
  courseIndexClose: async () => ({ ok: true, data: null }),
  listConversationsExplorer: async () => ({ ok: true, data: { conversations: [] } }),
} }));

// A course whose title is its whole goal, as an outline generated from a long goal can be.
const GOAL = 'Understand how the circulatory system moves oxygen from the lungs to every cell, and why it fails in heart disease.';

const held = { id: 'lesson-1', title: 'The heart as a pump', objective: 'Explain the cardiac cycle.', estimatedMinutes: 20, preparation: 'outline', blocks: [], completed: false } as unknown as LearningLessonDto;
const next: LearningLessonDto = { ...held, id: 'lesson-2', title: 'Blood vessels' };

function program(title: string, goal = GOAL): LearningProgramDto {
  return {
    outlineReview: null,
    summary: { id: 'program-1', title, goal, status: 'active', revision: 9, currentLessonId: 'lesson-1' },
    priorKnowledge: '', minutesPerSession: 30, modelName: 'Test model',
    modules: [{ id: 'module-1', title: 'Circulation', summary: 'How blood moves.', outcomes: ['Describe the cardiac cycle'], lessons: [held, next] }],
    sources: [],
  } as unknown as LearningProgramDto;
}

// A second module whose first lesson is done, so "the first lesson not done" is not "the first lesson".
const gas = { ...held, id: 'lesson-3', title: 'Gas exchange', objective: 'Explain diffusion across the alveoli.', completed: true } as LearningLessonDto;
const defenses: LearningLessonDto = { ...gas, id: 'lesson-4', title: 'Airway defenses', completed: false };

function twoModules(): LearningProgramDto {
  const course = program('Circulation');
  const second = { id: 'module-2', title: 'Respiration', summary: 'How air moves.', outcomes: ['Describe gas exchange'], lessons: [gas, defenses] } as unknown as LearningModuleDto;
  return { ...course, modules: [...course.modules, second] };
}

const job = (overrides: Partial<LearningGenerationJob>): LearningGenerationJob => ({
  id: 'job-1', programId: 'program-1', operationId: 'op', kind: 'lesson_preparation', payloadSha256: 'hash', baseRevisionNumber: 9,
  status: 'running', progressCompleted: 0, progressTotal: 1, progressMessage: 'Writing the draft', activity: null,
  resultId: null, heldLessonIds: [], error: null, retryOfJobId: null, createdAt: Date.now() - 60_000, startedAt: Date.now() - 60_000, finishedAt: null,
  ...overrides,
});

function show(course: LearningProgramDto, onReview = vi.fn(), destination?: StudyDestination, client = new QueryClient({ defaultOptions: { queries: { retry: false } } }), onPrepareModule = vi.fn()) {
  render(<QueryClientProvider client={client}>
    <ProgramWorkspace program={course} destination={destination} onBack={vi.fn()} onOpenProgram={vi.fn()} acceptance={{ onAccept: vi.fn(), pending: false }}
      preparation={{ onPrepare: vi.fn(), onPrepareModule, pending: false }} completion={{ onComplete: vi.fn(), pending: false }}
      onReview={onReview} />
  </QueryClientProvider>);
  return onReview;
}

describe('Course page', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    resetPortabilityRunStore();
    drills.mounts = 0;
    // One lesson held for review by a finished attempt, another being prepared now.
    api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [
      job({ id: 'job-2', createdAt: Date.now() }),
      job({ status: 'completed', heldLessonIds: ['lesson-1'], finishedAt: Date.now() - 120_000, createdAt: Date.now() - 600_000 }),
    ] } });
    api.review.mockImplementation(async (_programId: string, lessonId: string) => ({ ok: true, data: lessonId === 'lesson-1'
      ? review([unsupportedItem(1), unsupportedItem(2)], { lessonId })
      : null }));
  });

  it('the Lessons tab renders the goal once, one preparation status, and no inline claim review', async () => {
    show(program(GOAL));
    expect(await screen.findByText('2 statements need you')).toBeVisible();
    expect(screen.getAllByRole('region', { name: 'Lesson preparation' })).toHaveLength(1);
    expect(screen.queryAllByRole('region', { name: /claim review/i })).toHaveLength(0);
    // The title is the goal: shown once, with no Goal disclosure repeating it.
    expect(screen.getAllByText(GOAL)).toHaveLength(1);
    expect(screen.queryByText('Goal')).not.toBeInTheDocument();
    // No internal revision number and no claim text on the course page.
    expect(screen.queryByText(/Revision 9/)).not.toBeInTheDocument();
    expect(screen.queryByText('Statement number 1.')).not.toBeInTheDocument();
  });

  it('does not show preparation an update ended as the course\'s current preparation', async () => {
    const plan = { programId: 'program-1', jobs: [
      job({ status: 'cancelled', endedBy: 'update', progressMessage: 'Preparation starts again under the new pipeline', createdAt: Date.now() - 600_000, finishedAt: Date.now() - 300_000 }),
    ] };
    api.plan.mockResolvedValue({ ok: true, data: plan });
    api.review.mockResolvedValue({ ok: true, data: null });
    // Loaded before the first render: with the plan still on its way, any page would pass the checks below.
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    client.setQueryData(learningPlanKey('program-1'), plan);
    show(program(GOAL), vi.fn(), undefined, client);
    expect((await screen.findAllByRole('button', { name: 'Prepare lesson' })).length).toBeGreaterThan(0);
    expect(screen.queryByRole('region', { name: 'Lesson preparation' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Resume lesson preparation' })).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Retry lesson preparation' })).not.toBeInTheDocument();
  });

  describe('preparing a module', () => {
    const lessonAs = (id: string, title: string, preparation: 'outline' | 'ready'): LearningLessonDto => ({ ...held, id, title, preparation });
    const courseOf = (first: LearningLessonDto[], second: LearningLessonDto[]): LearningProgramDto => {
      const course = program('Circulation');
      const respiration = { id: 'module-2', title: 'Respiration', summary: 'How air moves.', outcomes: ['Describe gas exchange'], lessons: second } as unknown as LearningModuleDto;
      return { ...course, modules: [{ ...course.modules[0], lessons: first }, respiration] };
    };
    const queuedJob = (id: string, lessonId: string, age: number, status: 'running' | 'pending' = 'pending') =>
      job({ id, status, lessonIds: [lessonId], createdAt: Date.now() - age, startedAt: status === 'running' ? Date.now() - age : null });
    const three = () => courseOf([held, next, lessonAs('lesson-5', 'Capillaries', 'outline')], [lessonAs('lesson-6', 'Gas exchange', 'outline')]);
    const queueOfThree = () => api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [
      queuedJob('job-run', 'lesson-1', 3000, 'running'), queuedJob('job-two', 'lesson-2', 2000), queuedJob('job-three', 'lesson-5', 1000),
    ] } });

    it('says how many lessons are ahead of a queued lesson and cancels its job', async () => {
      const user = userEvent.setup();
      queueOfThree();
      show(three());
      const card = (await screen.findByRole('button', { name: /^Capillaries/ })).closest('article') as HTMLElement;
      expect(await within(card).findByText('Queued · 2 ahead')).toBeVisible();
      const second = screen.getByRole('button', { name: /^Blood vessels/ }).closest('article') as HTMLElement;
      expect(within(second).getByText('Queued · 1 ahead')).toBeVisible();
      api.cancel.mockResolvedValue({ ok: true, data: queuedJob('job-three', 'lesson-5', 1000) });
      await user.click(within(card).getByRole('button', { name: 'Pause' }));
      await waitFor(() => expect(api.cancel).toHaveBeenCalledWith({ operationId: expect.any(String), programId: 'program-1', jobId: 'job-three', expectedRevision: 9 }));
    });

    it('adds how many lessons are queued to the status line of the running one', async () => {
      queueOfThree();
      show(three());
      const region = await screen.findByRole('region', { name: 'Lesson preparation' });
      await waitFor(() => expect(within(region).getByRole('status')).toHaveTextContent('Preparing your lesson · Starting · 2 more queued'));
    });

    it('offers to prepare every unprepared lesson of the module and hands it the module', async () => {
      const user = userEvent.setup();
      api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [] } });
      const onPrepareModule = vi.fn();
      show(three(), vi.fn(), undefined, undefined, onPrepareModule);
      await user.click(await screen.findByRole('button', { name: 'Prepare all lessons' }));
      expect(onPrepareModule).toHaveBeenCalledWith(expect.objectContaining({ id: 'module-1' }));
    });

    it('offers nothing in a module whose lessons are all ready, and does in one that has an unprepared lesson', async () => {
      const user = userEvent.setup();
      api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [] } });
      show(courseOf([lessonAs('lesson-1', 'The heart as a pump', 'ready'), lessonAs('lesson-2', 'Blood vessels', 'ready')], [lessonAs('lesson-6', 'Gas exchange', 'outline')]));
      await screen.findByRole('heading', { level: 2, name: 'Circulation' });
      expect(screen.queryByRole('button', { name: 'Prepare all lessons' })).not.toBeInTheDocument();
      await user.click(screen.getByRole('button', { name: 'Journey: Respiration' }));
      expect(await screen.findByRole('button', { name: 'Prepare all lessons' })).toBeVisible();
    });

    it('offers nothing in a module whose lessons are all queued, and does in one that has an unqueued lesson', async () => {
      const user = userEvent.setup();
      api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [
        queuedJob('job-run', 'lesson-1', 2000, 'running'), queuedJob('job-two', 'lesson-2', 1000),
      ] } });
      show(courseOf([held, next], [lessonAs('lesson-6', 'Gas exchange', 'outline')]));
      expect(await screen.findAllByText(/^Queued/)).not.toHaveLength(0);
      expect(screen.queryByRole('button', { name: 'Prepare all lessons' })).not.toBeInTheDocument();
      await user.click(screen.getByRole('button', { name: 'Journey: Respiration' }));
      expect(await screen.findByRole('button', { name: 'Prepare all lessons' })).toBeVisible();
    });
  });

  it('has Quizzes as a primary tab, and Practice renders the unified Practice area with five cards', async () => {
    show(program(GOAL));
    const tabs = within(screen.getByRole('tablist', { name: 'Program workspace' })).getAllByRole('tab');
    expect(tabs.map((tab) => tab.textContent)).toEqual(['Lessons', 'Practice', 'Quizzes', 'Recall', 'Notebook', 'Tutor', 'Sources']);
    await userEvent.click(tabs[1]);
    expect(await screen.findByRole('heading', { level: 3, name: 'Explain' })).toBeVisible();
    expect(screen.getByRole('heading', { level: 3, name: 'Spot the mistakes' })).toBeVisible();
    expect(screen.getByRole('heading', { level: 3, name: 'Code' })).toBeVisible();
    expect(screen.getByRole('heading', { level: 3, name: 'Mock interview' })).toBeVisible();
    expect(screen.getByRole('heading', { level: 3, name: 'Role-play' })).toBeVisible();
    expect(screen.queryByRole('tablist', { name: 'Practice activities' })).not.toBeInTheDocument();
    expect(screen.queryByText(/Quick checks/)).not.toBeInTheDocument();
  });

  describe('Review drills', () => {
    const primaryTab = (name: string) => within(screen.getByRole('tablist', { name: 'Program workspace' })).getByRole('tab', { name });

    it('shows the drills of this course, and returns to Practice home on Back to Practice', async () => {
      const user = userEvent.setup();
      show(program(GOAL));
      await user.click(primaryTab('Practice'));
      expect(await screen.findByRole('heading', { level: 3, name: 'Spot the mistakes' })).toBeVisible();

      await user.click(within(screen.getByTestId('card-spot')).getByRole('button', { name: /^Start/ }));
      expect(await screen.findByText('Review drills of program-1')).toBeVisible();

      await user.click(screen.getByRole('button', { name: 'Back to Practice' }));
      expect(await screen.findByRole('heading', { level: 3, name: 'Spot the mistakes' })).toBeVisible();
      expect(screen.getByText('Review drills of program-1')).not.toBeVisible();
    });

    it('is mounted once, and stays so while the learner is on Lessons and back', async () => {
      const user = userEvent.setup();
      show(program(GOAL));
      expect(screen.queryByText('Review drills of program-1')).not.toBeInTheDocument();
      await user.click(primaryTab('Practice'));
      expect(screen.queryByText('Review drills of program-1')).not.toBeInTheDocument();

      await user.click(within(screen.getByTestId('card-spot')).getByRole('button', { name: /^Start/ }));
      expect(await screen.findByText('Review drills of program-1')).toBeVisible();
      expect(drills.mounts).toBe(1);

      await user.click(primaryTab('Lessons'));
      expect(screen.getByText('Review drills of program-1')).not.toBeVisible();

      await user.click(primaryTab('Practice'));
      expect(screen.getByText('Review drills of program-1')).toBeVisible();
      expect(drills.mounts).toBe(1);
    });

    it('opens from a destination on that tab', async () => {
      show(program(GOAL), vi.fn(), { programId: 'program-1', tab: 'drills' });
      expect(await screen.findByText('Review drills of program-1')).toBeVisible();
      expect(primaryTab('Practice')).toHaveAttribute('aria-selected', 'true');
    });

    it('reopens on the drills when they were the last Practice screen', async () => {
      const user = userEvent.setup();
      show(program(GOAL));
      await user.click(primaryTab('Practice'));
      await user.click(within(screen.getByTestId('card-spot')).getByRole('button', { name: /^Start/ }));
      expect(await screen.findByText('Review drills of program-1')).toBeVisible();

      await user.click(primaryTab('Lessons'));
      expect(screen.getByText('Review drills of program-1')).not.toBeVisible();

      await user.click(primaryTab('Practice'));
      expect(screen.getByText('Review drills of program-1')).toBeVisible();
    });
  });

  describe('the Practice tab', () => {
    const primaryTab = (name: string) => within(screen.getByRole('tablist', { name: 'Program workspace' })).getByRole('tab', { name });

    it('returns to the written attempt the learner left for another workspace tab', async () => {
      const user = userEvent.setup();
      show(program(GOAL));
      await user.click(primaryTab('Practice'));
      await user.click(within(await screen.findByTestId('card-explain')).getByRole('button', { name: /^Start/ }));
      expect(await screen.findByRole('group', { name: 'Written practice mode' })).toBeVisible();

      await user.click(primaryTab('Lessons'));
      await user.click(primaryTab('Practice'));
      expect(screen.getByRole('group', { name: 'Written practice mode' })).toBeVisible();
      expect(screen.queryByTestId('practice-home')).not.toBeInTheDocument();
    });

    it('returns to the retained screen when Practice is pressed from another tab, even as the render lands before the click', async () => {
      const user = userEvent.setup();
      show(program(GOAL));
      await user.click(primaryTab('Practice'));
      await user.click(within(await screen.findByTestId('card-explain')).getByRole('button', { name: /^Start/ }));
      expect(await screen.findByRole('group', { name: 'Written practice mode' })).toBeVisible();
      await user.click(primaryTab('Lessons'));

      const practice = primaryTab('Practice');
      fireEvent.mouseDown(practice);
      await waitFor(() => expect(practice).toHaveAttribute('aria-selected', 'true'));
      fireEvent.click(practice);
      expect(screen.getByRole('group', { name: 'Written practice mode' })).toBeVisible();
      expect(screen.queryByTestId('practice-home')).not.toBeInTheDocument();
    });

    it('opens the Practice page on Enter on the selected Practice tab', async () => {
      const user = userEvent.setup();
      show(program(GOAL));
      await user.click(primaryTab('Practice'));
      await user.click(within(await screen.findByTestId('card-explain')).getByRole('button', { name: /^Start/ }));
      expect(await screen.findByRole('group', { name: 'Written practice mode' })).toBeVisible();

      primaryTab('Practice').focus();
      await user.keyboard('{Enter}');
      expect(await screen.findByTestId('practice-home')).toBeVisible();
      expect(screen.queryByRole('group', { name: 'Written practice mode' })).not.toBeInTheDocument();
    });

    it('opens the Practice page when Practice is clicked while already selected', async () => {
      const user = userEvent.setup();
      show(program(GOAL));
      await user.click(primaryTab('Practice'));
      await user.click(within(await screen.findByTestId('card-explain')).getByRole('button', { name: /^Start/ }));
      expect(await screen.findByRole('group', { name: 'Written practice mode' })).toBeVisible();

      await user.click(primaryTab('Practice'));
      expect(await screen.findByTestId('practice-home')).toBeVisible();
      expect(screen.queryByRole('group', { name: 'Written practice mode' })).not.toBeInTheDocument();
    });
  });

  it('shows quizzes passed beside lessons complete in the course header', async () => {
    show(program(GOAL));
    expect(await screen.findByText('Quizzes passed')).toBeVisible();
  });

  it('keeps a goal that differs from the title behind one Goal disclosure', async () => {
    const user = userEvent.setup();
    show(program('Circulation'));
    expect(await screen.findByRole('heading', { level: 1, name: 'Circulation' })).toBeVisible();
    expect(screen.queryByText(GOAL)).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Goal' }));
    expect(screen.getAllByText(GOAL)).toHaveLength(1);
  });

  it('renders StudyHabitsBar and opens the learning guide', async () => {
    const user = userEvent.setup();
    show(program(GOAL));
    const guideButton = await screen.findByRole('button', { name: 'How to learn so it lasts' });
    expect(guideButton).toBeVisible();
    await user.click(guideButton);
    expect(await screen.findByRole('dialog')).toBeVisible();
    expect(screen.getByRole('heading', { name: 'How to learn so it lasts' })).toBeVisible();
  });

  it('keeps the streamlined 2-tier workspace header tools and compact focus timer popover accessible', async () => {
    const user = userEvent.setup();
    show(program('Circulation'));
    expect(await screen.findByRole('heading', { level: 1, name: 'Circulation' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'All programs' })).toBeVisible();

    const timerTrigger = screen.getByRole('button', { name: 'Focus timer and study habits' });
    await user.click(timerTrigger);
    expect(await screen.findByRole('button', { name: 'Start focus timer' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Focus guard' })).toBeVisible();
    await user.keyboard('{Escape}');

    const more = screen.getByRole('button', { name: 'More' });
    await user.click(more);
    expect(screen.getByRole('menuitem', { name: 'Plan' })).toBeVisible();
    expect(screen.getByRole('menuitem', { name: 'Canvas' })).toBeVisible();
    expect(screen.getByRole('menuitem', { name: 'Import & export' })).toBeVisible();
    await user.keyboard('{Escape}');

    const goal = screen.getByRole('button', { name: 'Goal' });
    await user.click(goal);
    expect(goal).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('dialog')).toHaveTextContent(GOAL);
    await user.keyboard('{Escape}');
    expect(goal).toHaveAttribute('aria-expanded', 'false');
    expect(goal).toHaveFocus();

    const moduleDetails = screen.getByRole('button', { name: 'Module details' });
    await user.click(moduleDetails);
    expect(moduleDetails).toHaveAttribute('aria-expanded', 'true');
    expect(screen.getByRole('heading', { name: 'Outcomes' })).toBeVisible();
    await user.keyboard('{Escape}');
    expect(moduleDetails).toHaveAttribute('aria-expanded', 'false');
    expect(moduleDetails).toHaveFocus();
  });

  it('opens the More menu from the keyboard, walks it with the arrow keys, and returns focus to More on Escape', async () => {
    const user = userEvent.setup();
    show(program('Circulation'));
    const more = await screen.findByRole('button', { name: 'More' });

    more.focus();
    await user.keyboard('{Enter}');
    const items = within(screen.getByRole('menu', { name: 'More workspace tools' })).getAllByRole('menuitem');
    expect(items.map((item) => item.textContent)).toEqual(['Plan', 'Canvas', 'Import & export']);
    expect(items[0]).toHaveFocus();

    await user.keyboard('{ArrowDown}');
    expect(items[1]).toHaveFocus();
    await user.keyboard('{End}');
    expect(items[2]).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(items[0]).toHaveFocus();
    await user.keyboard('{ArrowUp}');
    expect(items[2]).toHaveFocus();

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(more).toHaveFocus();
  });

  it('marks More as the current page while a tool behind it is open, and closes the menu on choosing', async () => {
    const user = userEvent.setup();
    show(program('Circulation'));
    const more = await screen.findByRole('button', { name: 'More' });
    expect(more).not.toHaveAttribute('aria-current');

    await user.click(more);
    await user.click(screen.getByRole('menuitem', { name: 'Import & export' }));
    expect(screen.queryByRole('menu')).not.toBeInTheDocument();
    expect(more).toHaveAttribute('aria-current', 'page');
    // The chosen tool takes focus as soon as it is open, with no wait for a frame.
    expect(screen.getByRole('tabpanel', { name: 'Import & export' })).toHaveFocus();

    await user.click(more);
    expect(screen.getByRole('menuitem', { name: 'Import & export' })).toHaveAttribute('aria-current', 'page');
    expect(screen.getByRole('menuitem', { name: 'Plan' })).not.toHaveAttribute('aria-current');
  });

  it('has one tabpanel, named by the selected tab, which every tab controls', async () => {
    const user = userEvent.setup();
    show(program('Circulation'));
    const tabs = within(screen.getByRole('tablist', { name: 'Program workspace' }));

    const lessons = await screen.findByRole('tabpanel', { name: 'Lessons' });
    expect(screen.getAllByRole('tabpanel')).toEqual([lessons]);
    expect(tabs.getByRole('tab', { name: 'Quizzes' })).toHaveAttribute('aria-controls', lessons.id);

    await user.click(tabs.getByRole('tab', { name: 'Quizzes' }));
    expect(await screen.findByRole('tabpanel', { name: 'Quizzes' })).toBe(lessons);
    expect(screen.getAllByRole('tabpanel')).toHaveLength(1);

    await user.click(tabs.getByRole('tab', { name: 'Practice' }));
    expect(await screen.findByRole('tabpanel', { name: 'Practice' })).toBe(lessons);
  });

  it('allows switching written practice to Feynman technique (Teach a beginner)', async () => {
    const user = userEvent.setup();
    show(program(GOAL));
    const tabs = within(screen.getByRole('tablist', { name: 'Program workspace' })).getAllByRole('tab');
    await user.click(tabs[1]);
    expect(await screen.findByRole('heading', { level: 3, name: 'Explain' })).toBeVisible();

    await user.click(within(screen.getByTestId('card-explain')).getByRole('button', { name: /^Start/ }));
    const practiceModes = await screen.findByRole('group', { name: 'Written practice mode' });
    expect(practiceModes).toBeVisible();
    const feynmanButton = within(practiceModes).getByRole('button', { name: 'Feynman technique (Teach a beginner)' });
    await user.click(feynmanButton);
    expect(feynmanButton).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByText(/The Feynman Technique · Teach a Beginner/i)).toBeVisible();
  });

  it('allows switching recall to Free recall (Brain dump) and Versioned cards & schedules', async () => {
    const user = userEvent.setup();
    show(program(GOAL));
    const tabs = within(screen.getByRole('tablist', { name: 'Program workspace' })).getAllByRole('tab');
    await user.click(tabs[3]);
    const recallModes = await screen.findByRole('group', { name: 'Recall view' });
    expect(recallModes).toBeVisible();

    const brainDumpButton = within(recallModes).getByRole('button', { name: 'Free recall (Brain dump)' });
    await user.click(brainDumpButton);
    expect(brainDumpButton).toHaveAttribute('aria-pressed', 'true');
    expect(await screen.findByText(/Close your books & write everything from memory/i)).toBeVisible();

    const evolutionButton = within(recallModes).getByRole('button', { name: 'Versioned cards & schedules' });
    await user.click(evolutionButton);
    expect(evolutionButton).toHaveAttribute('aria-pressed', 'true');
    expect(await screen.findByTestId('learning-recall-evolution')).toBeVisible();
  });

  describe('the course journey', () => {
    const picked = (name: 'Module' | 'Lesson context') => screen.getByRole('combobox', { name });

    beforeEach(() => {
      Element.prototype.scrollIntoView = vi.fn();
    });
    afterEach(() => {
      Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
    });

    it('opens a chosen module in the Lessons tab, on the lesson the module picker would choose', async () => {
      const user = userEvent.setup();
      show(twoModules());
      const tabs = within(screen.getByRole('tablist', { name: 'Program workspace' })).getAllByRole('tab');
      await user.click(tabs[1]);
      await screen.findByRole('heading', { level: 3, name: 'Explain' });
      await user.click(screen.getByRole('button', { name: 'Journey: Respiration' }));
      expect(await screen.findByRole('heading', { level: 2, name: 'Respiration' })).toBeVisible();
      expect(picked('Module')).toHaveTextContent('Module 2: Respiration');
      expect(picked('Lesson context')).toHaveTextContent('2. Airway defenses');
      expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    });

    it('moves back to an earlier module the same way', async () => {
      const user = userEvent.setup();
      show(twoModules());
      await user.click(screen.getByRole('button', { name: 'Journey: Respiration' }));
      await waitFor(() => expect(picked('Module')).toHaveTextContent('Module 2: Respiration'));
      await user.click(screen.getByRole('button', { name: 'Journey: Circulation' }));
      await waitFor(() => expect(picked('Module')).toHaveTextContent('Module 1: Circulation'));
      expect(picked('Lesson context')).toHaveTextContent('1. The heart as a pump');
    });

    it('opens a chosen lesson in its own module, and brings it into view', async () => {
      const user = userEvent.setup();
      show(twoModules());
      await user.click(screen.getByRole('button', { name: 'Journey: Gas exchange' }));
      expect(await screen.findByRole('heading', { level: 2, name: 'Respiration' })).toBeVisible();
      expect(picked('Module')).toHaveTextContent('Module 2: Respiration');
      expect(picked('Lesson context')).toHaveTextContent('1. Gas exchange');
      await waitFor(() => expect(Element.prototype.scrollIntoView).toHaveBeenCalledWith({ block: 'start', behavior: 'smooth' }));
    });
  });
});

describe('The course progress line', () => {
  const MINUTE = 60_000;
  const lessonJob = (lessonId: string, overrides: Partial<LearningGenerationJob> = {}) => job({ id: `job-${lessonId}`, lessonIds: [lessonId], ...overrides });
  const finished = (lessonId: string, minutes: number, overrides: Partial<LearningGenerationJob> = {}) => lessonJob(lessonId, {
    status: 'completed', resultId: lessonId, createdAt: 1_000_000, startedAt: 1_000_000, finishedAt: 1_000_000 + minutes * MINUTE, ...overrides,
  });
  const showCourse = (course: LearningProgramDto, jobs: LearningGenerationJob[], onLessonOpened = vi.fn()) => {
    api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs } });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const page = (current: LearningProgramDto) => <QueryClientProvider client={client}>
      <ProgramWorkspace program={current} onBack={vi.fn()} onOpenProgram={vi.fn()} acceptance={{ onAccept: vi.fn(), pending: false }}
        preparation={{ onPrepare: vi.fn(), onLessonOpened, pending: false }} completion={{ onComplete: vi.fn(), pending: false }} />
    </QueryClientProvider>;
    const view = render(page(course));
    return { onLessonOpened, update: (current: LearningProgramDto) => view.rerender(page(current)) };
  };
  /** Four lessons across two modules: lesson-3 ready, the rest outline. Each call returns lessons of its own, so a test may change them. */
  const course = () => {
    const base = twoModules();
    base.modules = base.modules.map((module) => ({ ...module, lessons: module.lessons.map((lesson) => ({ ...lesson })) }));
    base.modules[1].lessons[0] = { ...gas, preparation: 'ready' } as LearningLessonDto;
    return base;
  };

  beforeEach(() => {
    vi.resetAllMocks();
    window.sessionStorage.clear();
    api.review.mockResolvedValue({ ok: true, data: null });
  });

  it('counts the lessons ready, preparing, waiting and needing attention', async () => {
    showCourse(course(), [lessonJob('lesson-1'), lessonJob('lesson-2', { status: 'pending' }), lessonJob('lesson-4', { status: 'failed', error: 'The model stopped.' })]);
    expect(await screen.findByText('1 of 4 lessons ready · 1 preparing · 1 waiting · 1 needs attention')).toBeVisible();
  });

  it('counts a lesson held for review as needing attention, and says need for several', async () => {
    showCourse(course(), [
      lessonJob('lesson-1', { status: 'completed', heldLessonIds: ['lesson-1'], finishedAt: 5 }),
      lessonJob('lesson-2', { status: 'failed', error: 'The model stopped.' }),
    ]);
    expect(await screen.findByText('1 of 4 lessons ready · 2 need attention')).toBeVisible();
  });

  it('leaves out the parts that are zero but the first', async () => {
    showCourse(course(), [lessonJob('lesson-1', { status: 'pending' }), lessonJob('lesson-2', { status: 'pending' })]);
    expect(await screen.findByText('1 of 4 lessons ready · 2 waiting')).toBeVisible();
  });

  it('shows no progress line when nothing is in flight', async () => {
    showCourse(course(), []);
    expect(await screen.findByText('Lessons complete')).toBeVisible();
    expect(screen.queryByText(/lessons ready/)).not.toBeInTheDocument();
  });

  it('shows the median gap between finished lessons as the pace', async () => {
    showCourse(course(), [
      finished('lesson-1', 0), finished('lesson-2', 4), finished('lesson-3', 10), finished('lesson-5', 12),
      lessonJob('lesson-4', { status: 'pending' }),
    ]);
    expect(await screen.findByText('About one lesson every 4 min so far')).toBeVisible();
  });

  it('leaves the idle time before a batch out of the pace', async () => {
    const DAY = 24 * 60;
    showCourse(course(), [
      finished('lesson-1', 0),
      finished('lesson-2', DAY + 10, { createdAt: 1_000_000 + DAY * MINUTE }),
      finished('lesson-3', DAY + 14, { createdAt: 1_000_000 + DAY * MINUTE }),
      lessonJob('lesson-4', { status: 'pending' }),
    ]);
    expect(await screen.findByText('About one lesson every 4 min so far')).toBeVisible();
  });

  it('shows no pace when the lessons finished apart because nothing was waiting between them', async () => {
    showCourse(course(), [
      finished('lesson-1', 0),
      finished('lesson-2', 60, { createdAt: 1_000_000 + MINUTE }),
      lessonJob('lesson-4', { status: 'pending' }),
    ]);
    expect(await screen.findByText(/lessons ready/)).toBeVisible();
    expect(screen.queryByText(/About one lesson every/)).not.toBeInTheDocument();
  });

  it('shows no pace before two lessons have finished, or when a finished job only held its lesson for review', async () => {
    showCourse(course(), [
      finished('lesson-1', 0), finished('lesson-2', 4, { heldLessonIds: ['lesson-2'] }),
      lessonJob('lesson-4', { status: 'pending' }),
    ]);
    expect(await screen.findByText(/lessons ready/)).toBeVisible();
    expect(screen.queryByText(/About one lesson every/)).not.toBeInTheDocument();
  });

  it('shows each running lesson its own progress', async () => {
    const running = (checksCompleted: number, checksTotal: number) => ({
      phase: 'evidence', phaseStartedAt: 1, lastActivityAt: 1, lastCheckpointAt: null, lessonTitle: '', modelName: 'Test model',
      modelRunning: true, responseCharacters: 0, modelAttempt: 1, verificationPass: 1, checksCompleted, checksTotal, checksReused: 0,
      newReferences: null, claims: null, recentSteps: [],
    }) as unknown as LearningGenerationJob['activity'];
    showCourse(course(), [
      lessonJob('lesson-1', { activity: running(3, 10) }),
      lessonJob('lesson-2', { activity: running(7, 20), createdAt: Date.now() }),
    ]);
    const inCard = (lessonId: string) => within(document.getElementById(`lesson-${lessonId}`) as HTMLElement);
    expect(await inCard('lesson-1').findByText('Preparing · 3 of 10 checked')).toBeVisible();
    expect(await inCard('lesson-2').findByText('Preparing · 7 of 20 checked')).toBeVisible();
  });

  it('keeps a failed lesson preparation job visible while another queued lesson is running', async () => {
    showCourse(course(), [
      lessonJob('lesson-1', { status: 'failed', error: 'Citation pass timed out', finishedAt: Date.now() - 5_000, activity: { lessonTitle: 'Airway defenses' } as unknown as LearningGenerationJob['activity'] }),
      lessonJob('lesson-2', { status: 'running', createdAt: Date.now(), activity: { phase: 'evidence', lessonTitle: 'Gas exchange', recentSteps: [], modelRunning: true } as unknown as LearningGenerationJob['activity'] }),
    ]);
    expect(await screen.findByText(/Preparing Gas exchange/)).toBeVisible();
    const prepRegion = screen.getByRole('region', { name: 'Lesson preparation' });
    expect(within(prepRegion).getByText(/Lesson preparation failed · Airway defenses/)).toBeVisible();
    expect(prepRegion).toHaveTextContent('Citation pass timed out');
    const failedTitle = screen.getByRole('button', { name: 'The heart as a pump' });
    const failedCard = within(failedTitle.closest('article') as HTMLElement);
    expect(failedCard.getByText('Preparation failed')).toBeVisible();
  });

  it('minimizes the preparation banner into the toolbar strip and dismisses failed notices independently', async () => {
    const user = userEvent.setup();
    showCourse(course(), [
      lessonJob('lesson-1', { status: 'failed', error: 'Config error 1', finishedAt: Date.now() - 5_000, activity: { lessonTitle: 'The heart as a pump' } as unknown as LearningGenerationJob['activity'] }),
      lessonJob('lesson-4', { status: 'failed', error: 'Config error 2', finishedAt: Date.now() - 4_000, activity: { lessonTitle: 'Airway defenses' } as unknown as LearningGenerationJob['activity'] }),
      lessonJob('lesson-2', { status: 'running', createdAt: Date.now(), activity: { phase: 'evidence', lessonTitle: 'Blood vessels', recentSteps: [], modelRunning: true } as unknown as LearningGenerationJob['activity'] }),
    ]);

    const prepRegion = await screen.findByRole('region', { name: 'Lesson preparation' });
    expect(within(prepRegion).getByText(/2 lessons failed preparation/)).toBeVisible();

    await user.click(within(prepRegion).getByRole('button', { name: 'Dismiss failed preparation notices' }));
    expect(screen.queryByText(/lessons failed preparation/)).not.toBeInTheDocument();
    expect(screen.getByRole('region', { name: 'Lesson preparation' })).toHaveTextContent('Preparing Blood vessels');

    await user.click(screen.getByRole('button', { name: 'Minimize lesson preparation' }));
    expect(screen.queryByRole('region', { name: 'Lesson preparation' })).not.toBeInTheDocument();

    const showBtn = screen.getByRole('button', { name: 'Show lesson preparation' });
    await user.click(showBtn);
    expect(screen.getByRole('region', { name: 'Lesson preparation' })).toHaveTextContent('Preparing Blood vessels');
  });

  it('suppresses failed lesson preparation jobs once the lesson is ready or superseded by a newer job', async () => {
    const readyCourse = course();
    readyCourse.modules[0].lessons[0].preparation = 'ready';
    showCourse(readyCourse, [
      lessonJob('lesson-1', {
        id: 'job-failed-old',
        status: 'failed',
        error: 'Stale preparation error',
        createdAt: 100,
        finishedAt: 150,
        activity: { lessonTitle: 'The heart as a pump' } as unknown as LearningGenerationJob['activity'],
      }),
      lessonJob('lesson-1', {
        id: 'job-completed-new',
        status: 'completed',
        createdAt: 200,
        finishedAt: 250,
      }),
    ]);

    expect(await screen.findByText('Lessons complete')).toBeVisible();
    await waitFor(() => expect(api.plan).toHaveBeenCalled());
    expect(screen.queryByText(/Lesson preparation failed/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Retry lesson preparation' })).not.toBeInTheDocument();

    // Even when only the failed job remains in the list, a ready lesson must not show the failure banner.
    api.plan.mockResolvedValue({
      ok: true,
      data: {
        programId: 'program-1',
        jobs: [
          lessonJob('lesson-1', {
            id: 'job-failed-only',
            status: 'failed',
            error: 'Stale preparation error',
            createdAt: 100,
            finishedAt: 150,
            activity: { lessonTitle: 'The heart as a pump' } as unknown as LearningGenerationJob['activity'],
          }),
        ],
      },
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <ProgramWorkspace
          program={readyCourse}
          onBack={vi.fn()}
          onOpenProgram={vi.fn()}
          acceptance={{ onAccept: vi.fn(), pending: false }}
          preparation={{ onPrepare: vi.fn(), pending: false }}
          completion={{ onComplete: vi.fn(), pending: false }}
        />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(api.plan).toHaveBeenCalledTimes(2));
    expect(screen.queryByText(/Lesson preparation failed/)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Retry lesson preparation' })).not.toBeInTheDocument();
  });

  it('notifies onReaderContextChange when switching tabs so ReaderPane resets', async () => {
    const user = userEvent.setup();
    const onReaderContextChange = vi.fn();
    api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [] } });
    api.review.mockResolvedValue({ ok: true, data: null });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}>
      <ProgramWorkspace program={course()} onBack={vi.fn()} onOpenProgram={vi.fn()} acceptance={{ onAccept: vi.fn(), pending: false }}
        preparation={{ onPrepare: vi.fn(), pending: false }} completion={{ onComplete: vi.fn(), pending: false }} onReaderContextChange={onReaderContextChange} />
    </QueryClientProvider>);
    expect(onReaderContextChange).toHaveBeenCalledWith('lessons:');
    await user.click(screen.getByRole('tab', { name: 'Sources' }));
    await waitFor(() => expect(onReaderContextChange).toHaveBeenLastCalledWith('sources:'));
    await user.click(screen.getByRole('tab', { name: 'Quizzes' }));
    await waitFor(() => expect(onReaderContextChange).toHaveBeenLastCalledWith('quizzes:'));
  });

  it('calls onOpenProgram when a different course import finishes while ImportCourseFlow is unmounted', async () => {
    const onOpenProgram = vi.fn();
    api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [] } });
    api.review.mockResolvedValue({ ok: true, data: null });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(<QueryClientProvider client={client}>
      <ProgramWorkspace program={course()} onBack={vi.fn()} onOpenProgram={onOpenProgram} acceptance={{ onAccept: vi.fn(), pending: false }}
        preparation={{ onPrepare: vi.fn(), pending: false }} completion={{ onComplete: vi.fn(), pending: false }} />
    </QueryClientProvider>);

    act(() => {
      usePortabilityRunStore.setState((state) => ({
        importFlow: {
          ...state.importFlow,
          mountedCount: 0,
          importSeq: state.importFlow.importSeq + 1,
          lastImported: { programId: 'imported-copy', title: 'Imported copy' },
        },
      }));
    });

    await waitFor(() => expect(onOpenProgram).toHaveBeenCalledWith('imported-copy'));
  });

  describe('preparing ahead of the learner', () => {
    beforeEach(() => {
      Element.prototype.scrollIntoView = vi.fn();
    });
    afterEach(() => {
      Reflect.deleteProperty(Element.prototype, 'scrollIntoView');
    });

    const withLessonOneReady = () => {
      const base = course();
      base.modules[0].lessons[0].preparation = 'ready';
      return base;
    };

    it('asks once for the prepared lesson that is open', async () => {
      const { onLessonOpened } = showCourse(withLessonOneReady(), []);
      await waitFor(() => expect(onLessonOpened).toHaveBeenCalledWith('lesson-1'));
      expect(onLessonOpened).toHaveBeenCalledTimes(1);
    });

    it('asks for a prepared lesson the learner selects, and not for one that is not prepared', async () => {
      const user = userEvent.setup();
      const { onLessonOpened } = showCourse(withLessonOneReady(), []);
      await waitFor(() => expect(onLessonOpened).toHaveBeenCalledTimes(1));
      await user.click(screen.getByRole('button', { name: 'Journey: Blood vessels' }));
      await user.click(screen.getByRole('button', { name: 'Journey: Airway defenses' }));
      await user.click(screen.getByRole('button', { name: 'Journey: Gas exchange' }));
      await waitFor(() => expect(onLessonOpened).toHaveBeenLastCalledWith('lesson-3'));
      expect(onLessonOpened.mock.calls).toEqual([['lesson-1'], ['lesson-3']]);
    });

    it('asks when the open lesson becomes prepared', async () => {
      const { onLessonOpened, update } = showCourse(course(), []);
      expect(await screen.findByText('Lessons complete')).toBeVisible();
      expect(onLessonOpened).not.toHaveBeenCalled();
      update(withLessonOneReady());
      await waitFor(() => expect(onLessonOpened).toHaveBeenCalledWith('lesson-1'));
      expect(onLessonOpened).toHaveBeenCalledTimes(1);
    });

    it('never asks for a draft course', async () => {
      const draft = withLessonOneReady();
      draft.summary.status = 'draft';
      const { onLessonOpened } = showCourse(draft, []);
      expect(await screen.findByRole('button', { name: 'Start this course' })).toBeVisible();
      expect(onLessonOpened).not.toHaveBeenCalled();
    });
  });

  it('cycles Studio tutor chat through compact, half, wide, and back, and resets on tab switch', async () => {
    const user = userEvent.setup();
    api.plan.mockResolvedValue({ ok: true, data: { programId: 'program-1', jobs: [] } });
    api.review.mockResolvedValue({ ok: true, data: null });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const conversationsController = {
      deleteConversation: vi.fn(),
      renameConversation: vi.fn().mockResolvedValue(true),
      selectConversation: vi.fn(),
      regenerateResponse: vi.fn(),
      inFlightGenerations: new Map(),
      optimisticMessages: new Map(),
    } as unknown as ConversationsState;
    const { container } = render(
      <QueryClientProvider client={client}>
        <TooltipProvider delayDuration={0}>
          <ConversationSnapshotProvider value={conversationsController}>
            <ProgramWorkspace
              program={course()}
              onBack={vi.fn()}
              onOpenProgram={vi.fn()}
              acceptance={{ onAccept: vi.fn(), pending: false }}
              preparation={{ onPrepare: vi.fn(), pending: false }}
              completion={{ onComplete: vi.fn(), pending: false }}
            />
          </ConversationSnapshotProvider>
        </TooltipProvider>
      </QueryClientProvider>,
    );

    await user.click(screen.getByRole('tab', { name: 'Tutor' }));
    const workspace = container.querySelector('.studio-workspace') as HTMLElement;
    const headerWrapper = workspace.firstElementChild as HTMLElement;
    const sidebar = await screen.findByRole('complementary', { name: 'Tutor chats' });

    // Initial compact stage: workspace header and tutor sidebar are visible.
    expect(workspace).toHaveAttribute('data-tutor-expand-stage', 'compact');
    expect(workspace).not.toHaveClass('studio-workspace--half', 'studio-workspace--wide');
    expect(headerWrapper).not.toHaveClass('hidden');
    expect(sidebar).not.toHaveClass('hidden');

    // Click 1: compact -> half (sidebar hides and workspace widens, header stays visible).
    await user.click(screen.getByRole('button', { name: 'Expand chat halfway' }));
    expect(workspace).toHaveAttribute('data-tutor-expand-stage', 'half');
    expect(workspace).toHaveClass('studio-workspace--half');
    expect(workspace).not.toHaveClass('studio-workspace--wide');
    expect(headerWrapper).not.toHaveClass('hidden');
    expect(sidebar).toHaveClass('hidden');

    // Click 2: half -> wide (full widescreen hides workspace header too).
    await user.click(screen.getByRole('button', { name: 'Expand chat to widescreen' }));
    expect(workspace).toHaveAttribute('data-tutor-expand-stage', 'wide');
    expect(workspace).toHaveClass('studio-workspace--wide');
    expect(workspace).not.toHaveClass('studio-workspace--half');
    expect(headerWrapper).toHaveClass('hidden');
    expect(sidebar).toHaveClass('hidden');

    // Click 3: wide -> compact (everything restores).
    await user.click(screen.getByRole('button', { name: 'Collapse chat' }));
    expect(workspace).toHaveAttribute('data-tutor-expand-stage', 'compact');
    expect(workspace).not.toHaveClass('studio-workspace--half', 'studio-workspace--wide');
    expect(headerWrapper).not.toHaveClass('hidden');
    expect(sidebar).not.toHaveClass('hidden');

    // Leaving the Tutor tab while expanded resets back to compact on return.
    await user.click(screen.getByRole('button', { name: 'Expand chat halfway' }));
    expect(workspace).toHaveAttribute('data-tutor-expand-stage', 'half');
    await user.click(screen.getByRole('tab', { name: 'Lessons' }));
    await user.click(screen.getByRole('tab', { name: 'Tutor' }));
    expect(workspace).toHaveAttribute('data-tutor-expand-stage', 'compact');
  });
});
