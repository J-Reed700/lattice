import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import {
  STUDY_DECKS_KEY,
  learningMemoryKey,
  learningPracticeDueKey,
  learningRecallKey,
} from '@/features/learning/api/learningQueryKeys';
import { QuizResult, type LessonCompletion } from '@/features/learning/quizzes/QuizResult';
import { resetQuizStopStore } from '@/features/learning/quizzes/quizStopStore';
import { criterion, formItem, itemResult, quizForm, rationale, reveal, submission } from '@/features/learning/quizzes/quizTestData';
import type { LearningAssessmentFormDto, LearningGradeContestDto } from '@/lib/bindings';
import { useEditMode } from '@/shared/edits/editMode';
import { useEditorStore } from '@/shared/edits/editorStore';

vi.mock('@/components/TiptapEditor', () => ({ TiptapViewer: ({ content }: { content: string }) => <div>{content}</div> }));

const api = vi.hoisted(() => ({
  resume: vi.fn(), cancel: vi.fn(), plan: vi.fn(), contest: vi.fn(), override: vi.fn(), report: vi.fn(), misses: vi.fn(),
  correctedSince: vi.fn((_content: { kind: string; key: string } | null, _since: number | null) => false),
}));
vi.mock('@/shared/edits/useCorrectedSince', () => ({ useCorrectedSince: api.correctedSince }));
vi.mock('@/lib/api', async (importOriginal) => ({ ...(await importOriginal<typeof import('@/lib/api')>()), default: {
  resumeLearningQuizGrading: api.resume, cancelLearningGenerationJob: api.cancel, getLearningPlan: api.plan, contestLearningQuizGrade: api.contest,
  overrideLearningQuizGrade: api.override, reportLearningQuizItem: api.report, addLearningQuizMissesToRecall: api.misses,
} }));

const ok = <T,>(data: T) => ({ ok: true as const, data });
const choice = formItem('single_choice', { id: 'choice', prompt: 'Which step is rate-limiting?', options: ['Binding', 'Release'], selectedIndices: [1], keyReveal: reveal({ correctIndices: [0] }) });
const written = formItem('explanation', { id: 'written', prompt: 'Explain uncompetitive inhibition.', points: 4, textResponse: 'The inhibitor binds the ES complex.', keyReveal: reveal() });

function show(form: LearningAssessmentFormDto, completion?: LessonCompletion) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const wrapper = ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  return { ...render(<QuizResult form={form} sources={[]} programRevision={3} onBack={vi.fn()} onRetake={vi.fn()} retakePending={false} completion={completion} />, { wrapper }), client };
}

const submitted = (overrides: Partial<LearningAssessmentFormDto['submission'] & object>) => quizForm({ status: 'submitted', submittedAt: Date.UTC(2026, 9, 23), items: [choice, written], submission: submission(overrides) });

describe('quiz result', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    api.correctedSince.mockReturnValue(false);
    useEditMode.getState().set(false);
    useEditorStore.setState({ current: null, next: null });
    resetQuizStopStore();
  });

  it('never reads as a fail while a written answer is grading', () => {
    show(submitted({ passed: null, score: 0, pendingItems: 1, gradingJobId: 'job-1', itemResults: [
      itemResult({ itemId: 'choice', pointsEarned: 1, pointsPossible: 1 }),
      itemResult({ itemId: 'written', gradeStatus: 'pending', pointsEarned: 0, pointsPossible: 4, correct: null }),
    ] }));
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent('Result pending');
    expect(screen.getByRole('heading', { level: 2 })).toHaveFocus();
    expect(screen.getByText(/keyed answers 100/)).toBeVisible();
    expect(screen.getByText('Grading…')).toBeVisible();
    expect(screen.queryByText(/Not passed/)).not.toBeInTheDocument();
    expect(screen.queryByText('Not correct')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: /Stop/ })).toBeVisible();
    expect(screen.queryByRole('button', { name: /Add .* to Recall/ })).not.toBeInTheDocument();
  });

  it("says Couldn't grade yet with Retry grading when the grader stopped short", async () => {
    const user = userEvent.setup();
    const form = submitted({ passed: null, pendingItems: 1, gradingJobId: null, itemResults: [
      itemResult({ itemId: 'choice' }),
      itemResult({ itemId: 'written', gradeStatus: 'pending', pointsEarned: 0, pointsPossible: 4, feedback: "The model didn't explain this grade." }),
    ] });
    api.resume.mockResolvedValue(ok(form));
    show(form);
    expect(screen.getByText("Couldn't grade yet")).toBeVisible();
    expect(screen.getByText("The model didn't explain this grade.")).toBeVisible();
    expect(screen.queryByText('Not correct')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Retry grading' }));
    await waitFor(() => expect(api.resume).toHaveBeenCalledWith(expect.objectContaining({ programId: 'program-1', formId: 'form-1', operationId: expect.any(String) })));
  });

  it('offers Mark lesson complete after a pass and never completes the lesson by itself', async () => {
    const user = userEvent.setup();
    const onComplete = vi.fn();
    const form = submitted({ passed: true, score: 0.85, itemResults: [itemResult({ itemId: 'choice' }), itemResult({ itemId: 'written', gradeStatus: 'provisional', pointsEarned: 3, pointsPossible: 4, rationale: rationale() })], graderModel: 'Qwen3.5-9B' });
    const { rerender } = show(form, { completed: false, pending: false, onComplete });
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent('Passed');
    expect(screen.getByText(/Written answers: provisional, graded by Qwen3\.5-9B/)).toBeVisible();
    expect(onComplete).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Mark lesson complete' }));
    expect(onComplete).toHaveBeenCalledTimes(1);
    rerender(<QuizResult form={form} sources={[]} programRevision={3} onBack={vi.fn()} onRetake={vi.fn()} retakePending={false} completion={{ completed: true, pending: false, onComplete }} />);
    expect(screen.getByText('Lesson marked complete')).toBeVisible();
  });

  it('explains a lost point and adds the missed question to Recall', async () => {
    const user = userEvent.setup();
    api.misses.mockResolvedValue(ok({ cardsCreated: 2, deckId: 'deck' }));
    const { client } = show(submitted({ passed: false, score: 0.4, itemResults: [
      itemResult({ itemId: 'choice', pointsEarned: 0 }),
      itemResult({ itemId: 'written', gradeStatus: 'provisional', pointsEarned: 2, pointsPossible: 4, rationale: rationale({ criteria: [criterion({ verdict: 'missed', points: 0, whatWasMissing: 'No example given.' })] }) }),
    ] }));
    client.setQueryData(STUDY_DECKS_KEY, []);
    client.setQueryData(learningRecallKey('program-1'), {});
    client.setQueryData(learningMemoryKey('program-1'), {});
    client.setQueryData(learningPracticeDueKey('program-1'), {});
    expect(screen.getByRole('heading', { level: 2 })).toHaveTextContent('Not passed yet');
    expect(screen.getByText('Not correct')).toBeVisible();
    expect(screen.getByText('Why this lost points').closest('details')).toHaveAttribute('open');
    await user.click(screen.getByRole('button', { name: 'Add 2 missed questions to Recall' }));
    await waitFor(() => expect(api.misses).toHaveBeenCalledWith(expect.objectContaining({ itemIds: ['choice', 'written'] })));
    expect(await screen.findByText('Added 2 cards to Recall. You can edit them there.')).toBeVisible();
    expect(client.getQueryState(STUDY_DECKS_KEY)?.isInvalidated).toBe(true);
    expect(client.getQueryState(learningRecallKey('program-1'))?.isInvalidated).toBe(true);
    expect(client.getQueryState(learningMemoryKey('program-1'))?.isInvalidated).toBe(true);
    expect(client.getQueryState(learningPracticeDueKey('program-1'))?.isInvalidated).toBe(true);
  });

  it('allows an override only after an upheld regrade, and labels it everywhere', async () => {
    const user = userEvent.setup();
    const contest: LearningGradeContestDto = { id: 'c', status: 'upheld', note: 'I gave an example.', firstScore: 2, regradeScore: 2, regradeReason: null,
      firstRationale: rationale(), regradeRationale: rationale(), responseToNote: 'The example named no inhibitor.', createdAt: 0, decidedAt: 1 };
    const before = submitted({ passed: false, score: 0.6, itemResults: [itemResult({ itemId: 'choice' }), itemResult({ itemId: 'written', gradeStatus: 'provisional', pointsEarned: 2, pointsPossible: 4, rationale: rationale(), contest })] });
    const after = submitted({ passed: true, score: 1, scoreWithoutOverrides: 0.6, itemResults: [itemResult({ itemId: 'choice' }), itemResult({ itemId: 'written', gradeStatus: 'provisional', pointsEarned: 4, pointsPossible: 4, learnerOverride: true, rationale: rationale(), contest: { ...contest, status: 'overridden' } })] });
    api.override.mockResolvedValue(ok(after));
    const { rerender } = show(before);
    const regrade = within(screen.getByRole('region', { name: 'Your regrade request' }));
    expect(regrade.getByText('Regrade upheld the grade')).toBeVisible();
    expect(regrade.getByText('The example named no inhibitor.')).toBeVisible();
    expect(regrade.getByRole('region', { name: 'First grade' })).toBeVisible();
    await user.click(regrade.getByRole('button', { name: 'Override: count it as right' }));
    await user.click(regrade.getByRole('button', { name: 'Override' }));
    await waitFor(() => expect(api.override).toHaveBeenCalledWith(expect.objectContaining({ itemId: 'written', formId: 'form-1' })));
    rerender(<QuizResult form={after} sources={[]} programRevision={3} onBack={vi.fn()} onRetake={vi.fn()} retakePending={false} />);
    expect(screen.getAllByText('Overridden by you').length).toBeGreaterThan(0);
    expect(screen.getByText(/Score includes your override \(1 answer overridden by you\)/)).toBeVisible();
  });

  it('preserves Grading stopped across unmount and retries Stop on stale revision conflict', async () => {
    const user = userEvent.setup();
    const pendingForm = submitted({
      passed: null,
      score: 0,
      pendingItems: 1,
      gradingJobId: 'job-1',
      itemResults: [
        itemResult({ itemId: 'choice', pointsEarned: 1, pointsPossible: 1 }),
        itemResult({ itemId: 'written', gradeStatus: 'pending', pointsEarned: 0, pointsPossible: 4, correct: null }),
      ],
    });
    api.cancel
      .mockResolvedValueOnce({ ok: false, error: 'Program changed; reload and retry.', details: { code: 'CONFLICT' } })
      .mockResolvedValueOnce(ok({ id: 'job-1', status: 'cancelled' }));
    api.plan.mockResolvedValueOnce(ok({ programId: 'program-1', programRevision: 7, acceptedRevision: null, draftRevision: null, protectedLessonIds: [], previewChanges: [], requiredLessonCountBefore: 0, requiredLessonCountAfter: 0, resumeLessonId: null, jobs: [], latestDiagnostic: null }));

    const view1 = show(pendingForm);
    await user.click(screen.getByRole('button', { name: /Stop/ }));
    expect(await screen.findByText(/Grading stopped · 1 written answer waiting\./)).toBeVisible();
    expect(api.cancel).toHaveBeenCalledTimes(2);
    expect(api.cancel).toHaveBeenNthCalledWith(1, expect.objectContaining({ expectedRevision: 3, jobId: 'job-1' }));
    expect(api.cancel).toHaveBeenNthCalledWith(2, expect.objectContaining({ expectedRevision: 7, jobId: 'job-1' }));

    view1.unmount();
    const afterReloadForm = submitted({
      passed: null,
      score: 0,
      pendingItems: 1,
      gradingJobId: null,
      itemResults: [
        itemResult({ itemId: 'choice', pointsEarned: 1, pointsPossible: 1 }),
        itemResult({ itemId: 'written', gradeStatus: 'pending', pointsEarned: 0, pointsPossible: 4, correct: null, feedback: 'Grading stopped. Resume grading to finish.' }),
      ],
    });
    show(afterReloadForm);
    expect(screen.getByText(/Grading stopped · 1 written answer waiting\./)).toBeVisible();
    expect(screen.getByRole('button', { name: 'Resume grading' })).toBeVisible();
  });

  it('derives Grading stopped from backend cancelled feedback even with a fresh store', () => {
    show(submitted({
      passed: null,
      score: 0,
      pendingItems: 1,
      gradingJobId: null,
      itemResults: [
        itemResult({ itemId: 'choice', pointsEarned: 1, pointsPossible: 1 }),
        itemResult({ itemId: 'written', gradeStatus: 'pending', pointsEarned: 0, pointsPossible: 4, correct: null, feedback: 'Grading stopped. Resume grading to finish.' }),
      ],
    }));
    expect(screen.getByText(/Grading stopped · 1 written answer waiting\./)).toBeVisible();
    expect(screen.getByText('Grading stopped')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Resume grading' })).toBeVisible();
  });

  it('marks grading stopped via hook onSuccess even if QuizResult unmounts before cancel resolves', async () => {
    const user = userEvent.setup();
    let resolveCancel!: (v: unknown) => void;
    api.cancel.mockImplementationOnce(() => new Promise((r) => { resolveCancel = r; }));

    const pendingForm = submitted({
      passed: null,
      score: 0,
      pendingItems: 1,
      gradingJobId: 'job-unmount',
      itemResults: [
        itemResult({ itemId: 'choice', pointsEarned: 1, pointsPossible: 1 }),
        itemResult({ itemId: 'written', gradeStatus: 'pending', pointsEarned: 0, pointsPossible: 4, correct: null }),
      ],
    });
    const view1 = show(pendingForm);
    await user.click(screen.getByRole('button', { name: /Stop/ }));
    view1.unmount();

    resolveCancel(ok({ id: 'job-unmount', status: 'cancelled' }));
    await waitFor(() => expect(api.cancel).toHaveBeenCalledTimes(1));

    show(submitted({
      passed: null,
      score: 0,
      pendingItems: 1,
      gradingJobId: null,
      itemResults: [
        itemResult({ itemId: 'choice', pointsEarned: 1, pointsPossible: 1 }),
        itemResult({ itemId: 'written', gradeStatus: 'pending', pointsEarned: 0, pointsPossible: 4, correct: null }),
      ],
    }));
    expect(await screen.findByText(/Grading stopped · 1 written answer waiting\./)).toBeVisible();
  });

  it('offers Edit question in edit mode, opens the shared editor, and keeps item actions working', async () => {
    const user = userEvent.setup();
    useEditMode.getState().set(true);
    show(submitted({ passed: false, score: 0.4, itemResults: [
      itemResult({ itemId: 'choice', pointsEarned: 0 }),
      itemResult({ itemId: 'written', gradeStatus: 'provisional', pointsEarned: 2, pointsPossible: 4, rationale: rationale() }),
    ] }));
    await user.click(screen.getByRole('button', { name: 'Edit question 2' }));
    expect(useEditorStore.getState().current?.address).toEqual({
      content: { kind: 'learning.question', key: 'written' },
      path: null,
      fragment: null,
    });
    await user.click(screen.getByRole('button', { name: 'Report this question' }));
    expect(screen.getByLabelText('What is wrong with this question?')).toBeVisible();
  });

  it('shows a note when a question changed after the quiz was drawn, and hides it otherwise', () => {
    const drawnAt = 1_700_000_000_000;
    const form = {
      ...submitted({ itemResults: [itemResult({ itemId: 'choice' }), itemResult({ itemId: 'written' })] }),
      createdAt: drawnAt,
    };
    const { rerender } = show(form);
    expect(api.correctedSince).toHaveBeenCalledWith({ kind: 'learning.question', key: 'choice' }, drawnAt);
    expect(api.correctedSince).toHaveBeenCalledWith({ kind: 'learning.question', key: 'written' }, drawnAt);
    expect(screen.queryByText('This question was changed after this quiz was drawn. The quiz shows it as it was asked.')).not.toBeInTheDocument();

    api.correctedSince.mockImplementation((content) => content?.key === 'written');
    rerender(<QuizResult form={form} sources={[]} programRevision={3} onBack={vi.fn()} onRetake={vi.fn()} retakePending={false} />);
    expect(screen.getByText('This question was changed after this quiz was drawn. The quiz shows it as it was asked.')).toBeVisible();
  });
});
