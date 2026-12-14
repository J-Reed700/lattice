import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { LessonQuizCallout } from '@/features/learning/quizzes/LessonQuizCallout';
import { percent } from '@/features/learning/quizzes/quizCopy';
import { resetQuizLauncherStore } from '@/features/learning/quizzes/quizLauncherStore';
import { quizForm, quizOverview, quizStatus } from '@/features/learning/quizzes/quizTestData';
import { QuizzesOverview } from '@/features/learning/quizzes/QuizzesOverview';
import type { LearningLessonDto, LearningProgramDto, LearningQuizOverviewDto } from '@/lib/bindings';

/** What a reader sees: Testing Library normalises the no-break space in percent() to a plain one. */
const shown = (score: number) => percent(score).replace('\u00a0', ' ');

vi.mock('@/components/TiptapEditor', () => ({ TiptapViewer: ({ content }: { content: string }) => <div>{content}</div> }));

const api = vi.hoisted(() => ({ overview: vi.fn(), start: vi.fn(), prepare: vi.fn(), plan: vi.fn(), cancelJob: vi.fn() }));
vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/api')>()), default: {
  getLearningQuizOverview: api.overview, startLearningQuiz: api.start, prepareLearningQuizBank: api.prepare, getLearningPlan: api.plan, cancelLearningGenerationJob: api.cancelJob,
} }));

const ok = <T,>(data: T) => ({ ok: true as const, data });
const lesson = (id: string, title: string, ready: boolean) => ({ id, title, objective: '', estimatedMinutes: 20, preparation: ready ? 'ready' : 'outline', blocks: [], completed: false }) as unknown as LearningLessonDto;
const program = {
  summary: { id: 'program-1', status: 'active', revision: 1 }, sources: [],
  modules: [{ id: 'module-1', title: 'Foundations', summary: '', outcomes: [], lessons: [lesson('lesson-1', 'Enzyme kinetics', true), lesson('lesson-2', 'Inhibition', false)] }],
} as unknown as LearningProgramDto;
const attempt = (score: number) => ({ formId: 'best', score, passed: score >= 0.7, gradeStatus: 'deterministic' as const, submittedAt: 0, retakeOfFormId: null, overriddenItems: 0, pendingItems: 0, attemptNumber: 1 });

function wrap(ui: ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

function withLesson(quiz: Partial<LearningQuizOverviewDto['modules'][number]['lessons'][number]['quiz']>) {
  const base = quizOverview();
  base.modules[0].lessons[0].quiz = quizStatus(quiz);
  return base;
}

describe('Quizzes overview', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    resetQuizLauncherStore();
  });

  it('lists the exam, each module test and every lesson quiz with its verdict in words', async () => {
    const overview = withLesson({ verdict: 'not_passed', best: attempt(0.63), latest: attempt(0.63), attempts: 2, freshItems: 5 });
    overview.quizzesPassed = 0;
    api.overview.mockResolvedValue(ok(overview));
    wrap(<QuizzesOverview program={program} formId={null} onFormIdChange={vi.fn()} onOpenLesson={vi.fn()} />);
    expect(await screen.findByRole('heading', { name: 'Check what stuck, whenever you like' })).toBeVisible();
    expect(screen.getByText(`Pass marks: quiz ${shown(0.7)} · test ${shown(0.75)} · exam ${shown(0.75)}`)).toBeVisible();
    expect(screen.getByRole('heading', { name: 'Course exam' })).toBeVisible();
    const module = within(screen.getByRole('region', { name: /Module 1/ }));
    expect(module.getByText(`Not passed yet · best ${shown(0.63)}`)).toBeVisible();
    expect(module.getByText(/repeats 3 questions you have seen/)).toBeVisible();
    // An unprepared lesson is not locked: it says how its quiz gets written.
    expect(module.getByRole('button', { name: 'Prepare the lesson' })).toBeVisible();
    expect(module.getAllByText('Covers 1 of 2 lessons in this module', { exact: false }).length).toBeGreaterThan(0);
    expect(screen.getByRole('region', { name: 'Four ways to observe learning' })).toBeVisible();
  });

  it('expands all evidence signals in a dimension past the initial three', async () => {
    const user = userEvent.setup();
    const overview = quizOverview();
    overview.evidence = Array.from({ length: 5 }, (_, i) => ({
      id: `ev-${i + 1}`,
      programId: 'program-1',
      outcomeId: null,
      dimension: 'recall' as const,
      result: 'observed' as const,
      sourceKind: 'quiz' as const,
      sourceId: `quiz-${i + 1}`,
      observation: `Recall signal ${i + 1}`,
      evidenceQuote: null,
      observedAt: 1_790_000_000_000 - i * 1000,
    })) as unknown as LearningQuizOverviewDto['evidence'];
    api.overview.mockResolvedValue(ok(overview));

    wrap(<QuizzesOverview program={program} formId={null} onFormIdChange={vi.fn()} onOpenLesson={vi.fn()} />);
    const timeline = await screen.findByRole('region', { name: 'Four ways to observe learning' });
    expect(within(timeline).queryByText(/Recall signal 5/)).not.toBeInTheDocument();

    await user.click(within(timeline).getByRole('button', { name: 'Show all 5 signals' }));
    expect(within(timeline).getByText(/Recall signal 5/)).toBeVisible();

    await user.click(within(timeline).getByRole('button', { name: 'Show fewer' }));
    expect(within(timeline).queryByText(/Recall signal 5/)).not.toBeInTheDocument();
  });

  it('starts a retake with fresh questions from the latest attempt', async () => {
    const user = userEvent.setup();
    api.overview.mockResolvedValue(ok(withLesson({ verdict: 'not_passed', best: attempt(0.63), latest: { ...attempt(0.5), formId: 'latest' }, attempts: 2 })));
    api.start.mockResolvedValue(ok(quizForm({ id: 'new-form' })));
    const onFormIdChange = vi.fn();
    wrap(<QuizzesOverview program={program} formId={null} onFormIdChange={onFormIdChange} onOpenLesson={vi.fn()} />);
    const module = within(await screen.findByRole('region', { name: /Module 1/ }));
    await user.click(module.getByRole('button', { name: 'Retake' }));
    await waitFor(() => expect(onFormIdChange).toHaveBeenCalledWith('new-form'));
    expect(api.start).toHaveBeenCalledWith(expect.objectContaining({ scope: { kind: 'lesson', id: 'lesson-1' }, mode: 'graded', retakeOfFormId: 'latest' }));
  });

  it('tracks independent per-quiz busy states and errors and disables Prepare all while running', async () => {
    const user = userEvent.setup();
    const overview = quizOverview();
    overview.exam = quizStatus({ scope: { kind: 'course', id: null }, title: 'Course exam', bankStatus: 'not_prepared' });
    overview.modules[0].test = quizStatus({ scope: { kind: 'module', id: 'module-1' }, title: 'Module 1 test', bankStatus: 'not_prepared' });
    overview.modules[0].lessons[0].quiz = quizStatus({ scope: { kind: 'lesson', id: 'lesson-1' }, title: 'Enzyme kinetics', bankStatus: 'not_prepared' });
    api.overview.mockResolvedValue(ok(overview));

    let resolveExam!: (v: unknown) => void;
    let resolveModule!: (v: unknown) => void;
    api.prepare
      .mockImplementationOnce(() => new Promise((r) => { resolveExam = r; }))
      .mockImplementationOnce(() => new Promise((r) => { resolveModule = r; }))
      .mockResolvedValueOnce(ok({ id: 'job-3' }));

    wrap(<QuizzesOverview program={program} formId={null} onFormIdChange={vi.fn()} onOpenLesson={vi.fn()} />);
    const prepareAllBtn = await screen.findByRole('button', { name: 'Prepare all' });
    await user.click(prepareAllBtn);
    expect(screen.getByRole('button', { name: 'Preparing all…' })).toBeDisabled();

    resolveExam({ ok: false, error: 'Exam bank failed' });
    expect(await screen.findByText('Exam bank failed')).toBeVisible();

    resolveModule({ ok: false, error: 'Module test bank failed' });
    expect(await screen.findByText('Module test bank failed')).toBeVisible();
    // Earlier quiz error stays visible when the next quiz finishes/fails.
    expect(screen.getByText('Exam bank failed')).toBeVisible();
    expect(await screen.findByRole('button', { name: 'Prepare all' })).toBeEnabled();
  });

  it('keeps the first quiz busy while launching a second quiz concurrently', async () => {
    const user = userEvent.setup();
    const overview = quizOverview();
    overview.exam = quizStatus({ scope: { kind: 'course', id: null }, title: 'Course exam', bankStatus: 'ready', bankSize: 8 });
    overview.modules[0].lessons[0].quiz = quizStatus({ scope: { kind: 'lesson', id: 'lesson-1' }, title: 'Enzyme kinetics', bankStatus: 'ready', bankSize: 8 });
    api.overview.mockResolvedValue(ok(overview));

    let resolveFirst!: (v: unknown) => void;
    let resolveSecond!: (v: unknown) => void;
    api.start
      .mockImplementationOnce(() => new Promise((r) => { resolveFirst = r; }))
      .mockImplementationOnce(() => new Promise((r) => { resolveSecond = r; }));

    wrap(<QuizzesOverview program={program} formId={null} onFormIdChange={vi.fn()} onOpenLesson={vi.fn()} />);
    const examRegion = (await screen.findByRole('heading', { name: 'Course exam' })).closest('section')!;
    const moduleRegion = screen.getByRole('region', { name: /Module 1/ });

    await user.click(within(examRegion).getByRole('button', { name: /Start exam/i }));
    expect(within(examRegion).getByRole('button', { name: 'Starting…' })).toBeDisabled();

    await user.click(within(moduleRegion).getByRole('button', { name: /Start quiz/i }));
    // Starting the second quiz must not clear the busy state on the first.
    expect(within(examRegion).getByRole('button', { name: 'Starting…' })).toBeDisabled();
    expect(within(moduleRegion).getByRole('button', { name: 'Starting…' })).toBeDisabled();

    resolveSecond({ ok: false, error: 'Lesson quiz failed' });
    expect(await within(moduleRegion).findByText('Lesson quiz failed')).toBeVisible();
    expect(within(examRegion).getByRole('button', { name: 'Starting…' })).toBeDisabled();

    resolveFirst({ ok: false, error: 'Exam failed' });
    expect(await within(examRegion).findByText('Exam failed')).toBeVisible();
    expect(within(moduleRegion).getByText('Lesson quiz failed')).toBeVisible();
  });
});

describe('lesson quiz callout', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    resetQuizLauncherStore();
  });
  const enzyme = program.modules[0].lessons[0];

  it('offers the quiz, a practice round, and says nothing has been taken', async () => {
    api.overview.mockResolvedValue(ok(quizOverview()));
    wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={vi.fn()} onViewResult={vi.fn()} />);
    expect(await screen.findByRole('button', { name: /Start quiz/ })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Practice first' })).toBeVisible();
    expect(screen.getByText('Best: not taken yet')).toBeVisible();
    expect(screen.getByText('8 questions · about 12 min')).toBeVisible();
  });

  it('says a pass in words and offers a retake', async () => {
    api.overview.mockResolvedValue(ok(withLesson({ verdict: 'passed', best: attempt(0.88), latest: attempt(0.88), attempts: 1 })));
    wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={vi.fn()} onViewResult={vi.fn()} />);
    expect(await screen.findByText(`Passed · ${shown(0.88)}`)).toBeVisible();
    expect(screen.getByRole('button', { name: /Retake/ })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Review' })).toBeVisible();
  });

  it('shows the bank job’s step while questions are being prepared', async () => {
    api.overview.mockResolvedValue(ok(withLesson({ bankStatus: 'preparing', preparingJobId: 'job-1' })));
    api.plan.mockResolvedValue(ok({ programId: 'program-1', jobs: [{ id: 'job-1', status: 'running', progressCompleted: 1, progressTotal: 3, progressMessage: 'writing short answers' }] }));
    wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={vi.fn()} onViewResult={vi.fn()} />);
    expect(await screen.findByText('Preparing questions… step 2 of 3 (writing short answers)')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Preparing…' })).toBeDisabled();
    expect(screen.getByRole('button', { name: 'Stop' })).toBeEnabled();
  });

  it('stops a preparing quiz bank job from its Stop button', async () => {
    const user = userEvent.setup();
    api.overview.mockResolvedValue(ok(withLesson({ bankStatus: 'preparing', preparingJobId: 'job-1' })));
    api.plan.mockResolvedValue(ok({ programId: 'program-1', programRevision: 7, jobs: [{ id: 'job-1', status: 'running', progressCompleted: 0, progressTotal: 1, progressMessage: 'writing' }] }));
    api.cancelJob.mockResolvedValue(ok({ id: 'job-1', status: 'cancelled' }));
    wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={vi.fn()} onViewResult={vi.fn()} />);
    await user.click(await screen.findByRole('button', { name: 'Stop' }));
    expect(api.cancelJob).toHaveBeenCalledWith(expect.objectContaining({
      programId: 'program-1',
      jobId: 'job-1',
    }));
  });

  // Guard: the status the backend derives from the quiz job already drives this.
  it.each(['pending', 'running'])('says a lesson’s quiz questions are being written while its quiz job is %s', async (status) => {
    api.overview.mockResolvedValue(ok(withLesson({ bankStatus: 'preparing', preparingJobId: 'job-1', bankMessage: 'Writing quiz questions.' })));
    api.plan.mockResolvedValue(ok({ programId: 'program-1', jobs: [{ id: 'job-1', status, progressCompleted: 0, progressTotal: 1, progressMessage: "Writing this lesson's quiz questions" }] }));
    wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={vi.fn()} onViewResult={vi.fn()} />);
    expect(await screen.findByText("Preparing questions… step 1 of 1 (Writing this lesson's quiz questions)")).toBeVisible();
    expect(screen.queryByText('Questions not prepared yet')).not.toBeInTheDocument();
  });

  // Guard: with no quiz job and an empty bank the quiz says so as before; a failed job says it failed.
  it('still says the questions are not prepared when no quiz job exists, and that they failed when it did', async () => {
    api.overview.mockResolvedValue(ok(withLesson({ bankStatus: 'not_prepared', bankSize: 0, freshItems: 0 })));
    const first = wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={vi.fn()} onViewResult={vi.fn()} />);
    expect(await screen.findByText('Questions not prepared yet')).toBeVisible();
    first.unmount();
    api.overview.mockResolvedValue(ok(withLesson({ bankStatus: 'failed', bankSize: 0, freshItems: 0 })));
    wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={vi.fn()} onViewResult={vi.fn()} />);
    expect(await screen.findByText("Couldn't prepare questions yet")).toBeVisible();
    expect(screen.queryByText('Questions not prepared yet')).not.toBeInTheDocument();
  });

  it('resumes a paused quiz by its form', async () => {
    const user = userEvent.setup();
    const onOpenForm = vi.fn();
    api.overview.mockResolvedValue(ok(withLesson({ activeFormId: 'paused-form', activeFormPaused: true })));
    wrap(<LessonQuizCallout program={program} lesson={enzyme} onOpenForm={onOpenForm} onViewResult={vi.fn()} />);
    await user.click(await screen.findByRole('button', { name: 'Resume' }));
    expect(onOpenForm).toHaveBeenCalledWith('paused-form');
    expect(screen.getByText('Paused · Resume')).toBeVisible();
  });

  it('preserves Prepare all progress and per-quiz errors across unmount and remount', async () => {
    const user = userEvent.setup();
    const overview = quizOverview();
    overview.exam = quizStatus({ scope: { kind: 'course', id: null }, title: 'Course exam', bankStatus: 'not_prepared' });
    overview.modules[0].test = quizStatus({ scope: { kind: 'module', id: 'module-1' }, title: 'Module 1 test', bankStatus: 'not_prepared' });
    api.overview.mockResolvedValue(ok(overview));

    let resolveExam!: (v: unknown) => void;
    api.prepare
      .mockImplementationOnce(() => new Promise((r) => { resolveExam = r; }))
      .mockResolvedValueOnce({ ok: false, error: 'Module test failed' });

    const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
    const renderOverview = () => render(
      <QueryClientProvider client={client}>
        <QuizzesOverview program={program} formId={null} onFormIdChange={vi.fn()} onOpenLesson={vi.fn()} />
      </QueryClientProvider>,
    );

    const view1 = renderOverview();
    await user.click(await screen.findByRole('button', { name: 'Prepare all' }));
    expect(screen.getByRole('button', { name: 'Preparing all…' })).toBeDisabled();
    view1.unmount();

    const view2 = renderOverview();
    expect(await screen.findByRole('button', { name: 'Preparing all…' })).toBeDisabled();

    resolveExam({ ok: false, error: 'Exam failed while unmounted' });
    expect(await screen.findByText('Exam failed while unmounted')).toBeVisible();
    expect(await screen.findByText('Module test failed')).toBeVisible();
    expect(await screen.findByRole('button', { name: 'Prepare all' })).toBeEnabled();
    view2.unmount();
  });
});
