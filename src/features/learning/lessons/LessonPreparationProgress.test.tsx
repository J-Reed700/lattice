import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { useLearningPlan } from '@/features/learning/curriculum/useLearningPlan';
import { LessonPreparationStatus, type ReviewOpener } from '@/features/learning/lessons/LessonPreparationProgress';
import { claimItem, review } from '@/features/learning/lessons/review/claimReviewTestData';
import type { ErrorCode, LearningGenerationJob } from '@/lib/bindings';
import { learningProgramKey } from '@/shared/queryKeys/learningQueryKeys';
import { expectPlainError, findAlertWith } from '@/tests/plainErrors';


const api = vi.hoisted(() => ({ plan: vi.fn(), cancel: vi.fn(), retry: vi.fn(), review: vi.fn() }));
vi.mock('@/lib/api', () => ({ default: {
  getLearningPlan: api.plan, cancelLearningGenerationJob: api.cancel, retryLearningGenerationJob: api.retry,
  getLearningLessonClaimReview: api.review,
} }));

const job: LearningGenerationJob = {
  id: 'job-1', programId: 'program-1', operationId: 'operation-1', kind: 'lesson_preparation',
  payloadSha256: 'hash', baseRevisionNumber: 44, status: 'running', progressCompleted: 0,
  activity: null, progressTotal: 1, progressMessage: 'Writing the first lesson · 420 response characters received',
  resultId: null, heldLessonIds: [], error: null, retryOfJobId: null, createdAt: Date.now() - 60_000,
  startedAt: Date.now() - 60_000, finishedAt: null,
};

function Harness({ onReview }: { onReview?: ReviewOpener }) {
  const plan = useLearningPlan('program-1');
  return <LessonPreparationStatus job={plan.data?.jobs[0]} pending={false} programId="program-1" revision={44} lessonTitles={{ 'lesson-1': 'Phase changes' }} onReview={onReview} />;
}

function show(onReview?: ReviewOpener) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
  const view = render(<QueryClientProvider client={client}><MemoryRouter><Harness onReview={onReview} /></MemoryRouter></QueryClientProvider>);
  return { ...view, client };
}

/** Everything but the status line, the bar and the button sits behind Details. */
const openDetails = () => userEvent.click(screen.getByRole('button', { name: 'Details' }));

describe('Durable lesson preparation progress', () => {
  beforeEach(() => vi.resetAllMocks());
  afterEach(() => vi.useRealTimers());

  it('shows a saved connection interruption and resumes without a manual retry', async () => {
    let current: LearningGenerationJob = { ...job, status: 'pending',
      error: 'The model or network is temporarily unavailable. Preparation retries automatically while Lattice is open.',
      errorCode: 'NETWORK_ERROR',
      progressMessage: 'Connection interrupted; saved work will resume automatically',
    };
    api.plan.mockImplementation(async () => ({ ok: true, data: { jobs: [current] } }));
    const view = show();
    expect(await screen.findByRole('status')).toHaveTextContent('Preparation will resume automatically');
    expect(screen.getByText('Waiting to retry')).toBeVisible();
    const waitingSentence = "Can't reach the model server. Lattice keeps trying.";
    const notice = await findAlertWith(waitingSentence);
    expect(within(notice).getByText(/Your work is kept\./)).toBeVisible();
    await expectPlainError(notice, { headline: waitingSentence, raw: 'Preparation retries automatically while Lattice is open.' });
    await openDetails();
    expect(screen.getByRole('heading', { name: 'Preparation interrupted' })).toBeVisible();
    expect(screen.getByRole('button', { name: 'Pause lesson preparation' })).toBeEnabled();
    expect(screen.queryByRole('button', { name: 'Retry lesson preparation' })).not.toBeInTheDocument();
    expect(screen.queryByText('Waiting for a preparation slot')).not.toBeInTheDocument();
    expect(screen.queryByText('Waiting for model output')).not.toBeInTheDocument();
    current = { ...job, progressMessage: 'Resumed from saved checks' };
    await view.client.invalidateQueries();
    expect(await screen.findByText('Resumed from saved checks')).toBeVisible();
    expect(screen.queryByText('Waiting to retry')).not.toBeInTheDocument();
    expect(api.retry).not.toHaveBeenCalled();
    view.unmount(); view.client.clear();
  });

  it.each([
    ['DATABASE_BUSY', 'Another task is using the database. Lattice keeps trying.', false],
    ['NETWORK_ERROR', "Can't reach the model server. Lattice keeps trying.", true],
  ])('says what a %s wait is on, and offers model settings only when it is the model', async (errorCode, sentence, onModel) => {
    const waiting: LearningGenerationJob = { ...job, status: 'pending', errorCode: errorCode as ErrorCode,
      error: 'The wait is saved. Preparation retries automatically while Lattice is open.',
      progressMessage: 'Waiting to retry',
    };
    api.plan.mockImplementation(async () => ({ ok: true, data: { jobs: [waiting] } }));
    const view = show();
    const notice = await findAlertWith(sentence);
    expect(within(notice).queryByRole('button', { name: 'Open model settings' }) !== null).toBe(onModel);
    view.unmount(); view.client.clear();
  });

  it('explains the live checks, the plan, saved progress, research transitions and reopening', async () => {
    let current: LearningGenerationJob = { ...job, activity: {
      phase: 'evidence', phaseStartedAt: Date.now() - 600_000, lastActivityAt: Date.now() - 120_000,
      lastCheckpointAt: Date.now() - 180_000, lessonTitle: 'Understanding observations', modelName: 'Test model',
      modelRunning: true, responseCharacters: 0, modelAttempt: 1, verificationPass: 2,
      checksCompleted: 77, checksTotal: 164, checksReused: 30, newReferences: null, claims: null,
      statements: { sourced: 90, reasoning: 54, common: 20 }, modelCalls: 112, modelCallsCeiling: 278,
      recentSteps: [{ phase: 'coverage', startedAt: Date.now() - 700_000 }, { phase: 'evidence', startedAt: Date.now() - 600_000 }],
    } };
    api.plan.mockImplementation(async () => ({ ok: true, data: { jobs: [current] } }));
    const view = show();
    // Collapsed: one status line and the bar; the details are not on the page.
    expect(await screen.findByRole('status')).toHaveTextContent('Preparing Understanding observations · Fact checks & repairs');
    expect(screen.getByRole('progressbar', { name: 'Statement checks this pass' })).toHaveAttribute('aria-valuenow', '77');
    expect(screen.queryByRole('heading', { name: 'Verifying factual statements' })).not.toBeInTheDocument();
    await openDetails();
    expect(screen.getByRole('heading', { name: 'Verifying factual statements' })).toBeVisible();
    expect(screen.getByText('77 / 164 checked')).toBeVisible();
    expect(screen.getByText('87')).toBeVisible();
    expect(screen.getByText('164 statements: 90 to check against their sources, 54 to check for consistency, 20 common knowledge')).toBeVisible();
    expect(screen.getByText('112 calls so far, at most 278')).toBeVisible();
    expect(screen.queryByText(/sent back|need attention|needed attention|Pass \d/i)).not.toBeInTheDocument();
    expect(screen.getByText(/Checkpoint saved at/)).toBeVisible();
    expect(screen.getByText(/No new output or completed step/)).toBeVisible();
    expect(screen.getByText('Waiting for model output')).toBeVisible();
    expect(within(screen.getByRole('list', { name: 'Preparation workflow' })).getByText('Fact checks & repairs')).toHaveAttribute('aria-current', 'step');
    await openDetails();
    expect(screen.getByRole('button', { name: 'Details' })).toHaveAttribute('aria-expanded', 'false');
    expect(screen.queryByText('Waiting for model output')).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Pause lesson preparation' })).toBeVisible();
    await openDetails();
    await userEvent.click(screen.getByText('Recent activity'));
    expect(screen.getByText('Checking every section is covered')).toBeVisible();
    current = { ...current, progressMessage: 'Saving additional references', activity: { ...current.activity!, phase: 'research', modelRunning: false } };
    await view.client.invalidateQueries();
    expect(await screen.findByRole('heading', { name: 'Researching unresolved statements' })).toBeVisible();
    expect(screen.getByText('Last statement checks')).toBeVisible();
    expect(screen.queryByText('Waiting for model output')).not.toBeInTheDocument();
    view.unmount(); view.client.clear();
    const reopened = show();
    expect(await screen.findByRole('status')).toHaveTextContent('Fact checks & repairs');
    await openDetails();
    expect(screen.getByRole('heading', { name: 'Researching unresolved statements' })).toBeVisible();
    expect(screen.getByText('77 / 164 checked')).toBeVisible();
    reopened.unmount(); reopened.client.clear();
  });

  it('lists the quiz stage between fact checks and publishing, and marks Publish current when the lesson is saved', async () => {
    const current: LearningGenerationJob = { ...job, activity: {
      phase: 'publishing', phaseStartedAt: Date.now() - 5_000, lastActivityAt: Date.now() - 1_000,
      lastCheckpointAt: null, lessonTitle: 'Understanding observations', modelName: 'Test model',
      modelRunning: false, responseCharacters: 0, modelAttempt: 1, verificationPass: 1,
      checksCompleted: 0, checksTotal: 0, checksReused: 0, newReferences: null, claims: null,
      statements: null, modelCalls: 0, modelCallsCeiling: null, recentSteps: [],
    } };
    api.plan.mockImplementation(async () => ({ ok: true, data: { jobs: [current] } }));
    const view = show();
    await screen.findByRole('status');
    await openDetails();
    const steps = within(screen.getByRole('list', { name: 'Preparation workflow' })).getAllByRole('listitem');
    expect(steps.map((step) => step.textContent?.replace(/^\d+/, ''))).toEqual([
      'References', 'Draft', 'Teaching review', 'Coverage & examples', 'Fact checks & repairs', 'Publish',
    ]);
    expect(steps.filter((step) => step.getAttribute('aria-current') === 'step').map((step) => step.textContent)).toEqual(['6Publish']);
    view.unmount(); view.client.clear();
  });

  it('keeps Fact checks & repairs current while the repaired draft goes back through the teaching review', async () => {
    const current: LearningGenerationJob = { ...job, activity: {
      phase: 'review', reached: 'repair', phaseStartedAt: Date.now() - 5_000, lastActivityAt: Date.now() - 1_000,
      lastCheckpointAt: null, lessonTitle: 'Understanding observations', modelName: 'Test model',
      modelRunning: false, responseCharacters: 0, modelAttempt: 1, verificationPass: 2,
      checksCompleted: 0, checksTotal: 0, checksReused: 0, newReferences: null, claims: null,
      statements: null, modelCalls: 0, modelCallsCeiling: null, recentSteps: [],
    } };
    api.plan.mockImplementation(async () => ({ ok: true, data: { jobs: [current] } }));
    const view = show();
    expect(await screen.findByRole('status')).toHaveTextContent('Preparing Understanding observations · Fact checks & repairs');
    await openDetails();
    const steps = within(screen.getByRole('list', { name: 'Preparation workflow' })).getAllByRole('listitem');
    expect(steps.filter((step) => step.getAttribute('aria-current') === 'step').map((step) => step.textContent)).toEqual(['5Fact checks & repairs']);
    expect(screen.getByRole('heading', { name: 'Checking the repaired draft again' })).toBeVisible();
    view.unmount(); view.client.clear();
  });

  it('rejoins an existing job, polls real progress, and refreshes the lesson on completion', async () => {
    let current = job;
    api.plan.mockImplementation(async () => ({ ok: true, data: { programId: 'program-1', jobs: [current] } }));
    const { client, unmount } = show();
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    expect(await screen.findByRole('status')).toHaveTextContent('Preparing your lesson');
    expect(screen.getByRole('button', { name: 'Pause lesson preparation' })).toBeEnabled();
    await openDetails();
    expect(screen.getByText(/420 response characters/)).toBeVisible();
    expect(screen.getByText(/quitting pauses it, and it resumes from saved checkpoints/)).toBeVisible();
    current = { ...job, status: 'completed', progressCompleted: 1 };
    await waitFor(() => expect(screen.queryByRole('region', { name: 'Lesson preparation' })).not.toBeInTheDocument(), { timeout: 4_000 });
    expect(api.plan.mock.calls.length).toBeGreaterThan(1);
    expect(invalidate).toHaveBeenCalledWith({ queryKey: learningProgramKey('program-1') });
    unmount(); client.clear();
  });

  it('says nothing of the plan before the statements are sorted, then shows it with the calls made beside the most there can be', async () => {
    const sorting = {
      phase: 'evidence' as const, phaseStartedAt: Date.now(), lastActivityAt: Date.now(), lastCheckpointAt: Date.now(),
      lessonTitle: 'Understanding observations', modelName: 'Test model', modelRunning: true,
      responseCharacters: 0, modelAttempt: 1, verificationPass: 1, checksCompleted: 0,
      checksTotal: 73, checksReused: 0, newReferences: null, claims: null, recentSteps: [],
    };
    let current: LearningGenerationJob = { ...job, activity: { ...sorting, modelCalls: 2 } };
    api.plan.mockImplementation(async () => ({ ok: true, data: { jobs: [current] } }));
    const view = show();
    await screen.findByRole('status');
    await openDetails();
    expect(await screen.findByText('2 calls so far')).toBeVisible();
    expect(screen.queryByText(/statements:/)).not.toBeInTheDocument();
    expect(screen.queryByText(/at most/)).not.toBeInTheDocument();
    current = { ...current, activity: { ...sorting, statements: { sourced: 36, reasoning: 29, common: 8 }, modelCalls: 40, modelCallsCeiling: 278, checksCompleted: 12 } };
    await view.client.invalidateQueries();
    expect(await screen.findByText('73 statements: 36 to check against their sources, 29 to check for consistency, 8 common knowledge')).toBeVisible();
    expect(screen.getByText('40 calls so far, at most 278')).toBeVisible();
    expect(screen.getByText('12 / 73 checked')).toBeVisible();
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuetext', expect.stringContaining('40 calls so far, at most 278'));
    current = { ...current, activity: { ...current.activity!, modelCalls: 90, modelCallsCeiling: 251, checksCompleted: 40 } };
    await view.client.invalidateQueries();
    expect(await screen.findByText('90 calls so far, at most 251')).toBeVisible();
    expect(screen.queryByText(/40 calls so far/)).not.toBeInTheDocument();
    current = { ...current, activity: { ...current.activity!, checksCompleted: 73, phase: 'research', modelRunning: false } };
    await view.client.invalidateQueries();
    expect(await screen.findByRole('heading', { name: 'Researching unresolved statements' })).toBeVisible();
    expect(screen.getByText('73 / 73 checked')).toBeVisible();
    expect(screen.getByText(/Checking finished\. Additional evidence is being researched/)).toBeVisible();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
    expect(screen.queryByText('Still to check')).not.toBeInTheDocument();
    view.unmount(); view.client.clear();
  });

  it('keeps repair work and an advancing quiet-period clock visible instead of a finished check bar', () => {
    vi.useFakeTimers();
    const now = Date.now();
    const current: LearningGenerationJob = { ...job,
      progressMessage: 'Correcting affected section 4 of 9 · Waiting for the model’s response',
      activity: {
        phase: 'repair', phaseStartedAt: now - 600_000, lastActivityAt: now - 120_000,
        lastCheckpointAt: now - 120_000, lessonTitle: 'Understanding observations', modelName: 'Test model',
        modelRunning: true, responseCharacters: 0, modelAttempt: 1, verificationPass: 43,
        checksCompleted: 170, checksTotal: 170, checksReused: 55, newReferences: null, claims: null, recentSteps: [],
      },
    };
    const client = new QueryClient();
    const panel = (value: LearningGenerationJob) => <QueryClientProvider client={client}><LessonPreparationStatus job={value} pending={false} programId="program-1" revision={44} /></QueryClientProvider>;
    const view = render(panel(current));
    expect(screen.getByRole('status')).toHaveTextContent('Preparing Understanding observations · Fact checks & repairs');
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Details' }));
    expect(screen.getByText('Lesson not ready yet')).toBeVisible();
    expect(screen.getByText(/Checking finished\. The affected sections are being corrected before another review/)).toBeVisible();
    expect(screen.getByText(/Correcting affected section 4 of 9/)).toBeVisible();
    expect(screen.getByText('Last reported progress · 2m 0s ago')).toBeVisible();
    expect(screen.queryByRole('progressbar')).not.toBeInTheDocument();
    expect(screen.queryByText('Still to check')).not.toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Repairing the draft' })).toBeVisible();
    expect(screen.getByText(/Correcting affected section 4 of 9/)).toBeVisible();
    expect(screen.getByText('Waiting for model output')).toBeVisible();
    act(() => vi.advanceTimersByTime(65_000));
    expect(screen.getByText('Last reported progress · 3m 5s ago')).toBeVisible();
    expect(screen.getByText(/The request is still open, but the model has not reported more progress/)).toBeVisible();
    view.rerender(panel({ ...current, progressMessage: 'Correcting affected section 5 of 9', activity: { ...current.activity!, lastActivityAt: Date.now(), responseCharacters: 420 } }));
    expect(screen.getByText('Last reported progress · 0s ago')).toBeVisible();
    expect(screen.getByText('Receiving model output')).toBeVisible();
    expect(screen.getByText(/Correcting affected section 5 of 9/)).toBeVisible();
    expect(screen.queryByText(/No new output or completed step/)).not.toBeInTheDocument();
    view.unmount(); client.clear();
  });

  it.each(['running', 'pending'] as const)('pauses a %s job with details collapsed and resumes saved work only on request after reopening', async (status) => {
    const user = userEvent.setup();
    let current: LearningGenerationJob = { ...job, status,
      error: status === 'pending' ? 'The model is unavailable. Preparation will retry automatically.' : null,
      activity: {
        phase: 'evidence', phaseStartedAt: Date.now() - 60_000, lastActivityAt: Date.now(),
        lastCheckpointAt: Date.now(), lessonTitle: 'Understanding observations', modelName: 'Previous main model',
        modelRunning: true, responseCharacters: 420, modelAttempt: 1, verificationPass: 2,
        checksCompleted: 77, checksTotal: 164, checksReused: 30, newReferences: null, claims: null, recentSteps: [],
      },
    };
    api.plan.mockImplementation(async () => ({ ok: true, data: { jobs: [current] } }));
    api.cancel.mockImplementation(async () => {
      current = { ...current, status: 'cancelled', error: null, progressMessage: 'Cancelled', finishedAt: Date.now() };
      return { ok: true, data: current };
    });
    api.retry.mockImplementation(async () => {
      current = { ...current, id: 'job-2', retryOfJobId: 'job-1', status: 'pending', progressMessage: 'Retry queued', finishedAt: null };
      return { ok: true, data: current };
    });
    const { client, unmount } = show();
    await user.click(await screen.findByRole('button', { name: 'Pause lesson preparation' }));
    expect(api.cancel).toHaveBeenCalledWith(expect.objectContaining({ programId: 'program-1', jobId: 'job-1', expectedRevision: 44 }));
    expect(await screen.findByRole('button', { name: 'Resume lesson preparation' })).toBeEnabled();
    expect(screen.getByRole('status')).toHaveTextContent('Lesson preparation paused');
    expect(screen.getByRole('status')).toHaveTextContent('at verifying factual statements');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    expect(screen.queryByText('Cancelled')).not.toBeInTheDocument();
    expect(screen.queryByText('Waiting to retry')).not.toBeInTheDocument();
    unmount(); client.clear();

    const reopened = show();
    const resumeButton = await screen.findByRole('button', { name: 'Resume lesson preparation' });
    await user.click(screen.getByRole('button', { name: 'Details' }));
    expect(screen.getByText(/stays paused until you choose Resume, even after reopening/)).toBeVisible();
    expect(screen.getByText(/Lesson writing and fact-checking use the main model/)).toBeVisible();
    expect(screen.getByText(/Resume uses your current model settings/)).toBeVisible();
    expect(screen.getByText('77 / 164 checked')).toBeVisible();
    expect(screen.queryByText('Receiving model output')).not.toBeInTheDocument();
    expect(screen.queryByText(/quitting pauses it/)).not.toBeInTheDocument();
    expect(api.retry).not.toHaveBeenCalled();
    await user.click(resumeButton);
    expect(await screen.findByText('Retry queued')).toBeVisible();
    expect(api.retry).toHaveBeenCalledWith(expect.objectContaining({ jobId: 'job-1' }));
    expect(screen.getByText('77 / 164 checked')).toBeVisible();
    expect(screen.getByRole('button', { name: 'Pause lesson preparation' })).toBeEnabled();
    reopened.unmount(); reopened.client.clear();
  });

  it('keeps failed jobs distinct from a user pause, offers Retry, and allows dismissing', async () => {
    const user = userEvent.setup();
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [{ ...job, status: 'failed', error: 'The draft needs another review.' }] } });
    const { client, unmount } = show();
    expect(await screen.findByRole('alert')).toHaveTextContent('The draft needs another review.');
    expect(screen.getByRole('status')).toHaveTextContent('Lesson preparation failed');
    expect(screen.getByRole('button', { name: 'Retry lesson preparation' })).toBeEnabled();
    expect(screen.queryByRole('button', { name: 'Resume lesson preparation' })).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Dismiss failed preparation' }));
    expect(screen.queryByRole('region', { name: 'Lesson preparation' })).not.toBeInTheDocument();
    unmount(); client.clear();
  });

  it('collapses multiple failed jobs into a single summary line with expand and batch dismiss', async () => {
    const user = userEvent.setup();
    const failedJobs: LearningGenerationJob[] = [
      { ...job, id: 'fail-1', status: 'failed', error: 'Configuration error.', activity: { ...job.activity!, lessonTitle: 'SMART on FHIR' } },
      { ...job, id: 'fail-2', status: 'failed', error: 'Configuration error.', activity: { ...job.activity!, lessonTitle: 'Vendor Ecosystems' } },
      { ...job, id: 'fail-3', status: 'failed', error: 'Configuration error.', activity: { ...job.activity!, lessonTitle: 'Client Registration' } },
    ];
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const view = render(
      <QueryClientProvider client={client}>
        <MemoryRouter>
          <LessonPreparationStatus job={job} failedJobs={failedJobs} pending={false} programId="program-1" revision={44} />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    expect(screen.getByText(/3 lessons failed preparation/)).toBeVisible();
    expect(screen.queryByText('Lesson preparation failed · Vendor Ecosystems')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Show 3 failed' }));
    expect(screen.getByText('Lesson preparation failed · Vendor Ecosystems')).toBeVisible();
    await user.click(screen.getByRole('button', { name: 'Dismiss failed preparation notices' }));
    expect(screen.queryByText(/lessons failed preparation/)).not.toBeInTheDocument();
    expect(screen.getByRole('status')).toHaveTextContent('Preparing your lesson');
    view.unmount(); client.clear();
  });

  it('shows a pause failure without pretending the job stopped', async () => {
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [job] } });
    api.cancel.mockResolvedValue({ ok: false, error: 'The database is unavailable.' });
    const { client, unmount } = show();
    await userEvent.click(await screen.findByRole('button', { name: 'Pause lesson preparation' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('The database is unavailable.');
    expect(screen.getByRole('status')).toHaveTextContent('Preparing your lesson');
    unmount(); client.clear();
  });

  it('keeps a lesson paused when resuming fails and shows the error with details collapsed', async () => {
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [{ ...job, status: 'cancelled', progressMessage: 'Cancelled' }] } });
    api.retry.mockResolvedValue({ ok: false, error: 'The database is unavailable.' });
    const { client, unmount } = show();
    await userEvent.click(await screen.findByRole('button', { name: 'Resume lesson preparation' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('The database is unavailable.');
    expect(screen.getByRole('status')).toHaveTextContent('Lesson preparation paused');
    expect(screen.getByRole('button', { name: 'Resume lesson preparation' })).toBeEnabled();
    unmount(); client.clear();
  });

  it('shows a held lesson as one line with Review, never as a failure', async () => {
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [{ ...job, status: 'completed', heldLessonIds: ['lesson-1'], progressMessage: 'Needs your review: 1 statement', finishedAt: Date.now() - 1_000 }] } });
    api.review.mockResolvedValue({ ok: true, data: review([claimItem()]) });
    const onReview = vi.fn();
    const { client, unmount } = show(onReview);
    const region = await screen.findByRole('region', { name: 'Lesson preparation' });
    expect(await within(region).findByText('— 1 statement needs you')).toBeVisible();
    expect(within(region).getByText('Phase changes')).toBeVisible();
    expect(api.review).toHaveBeenCalledWith('program-1', 'lesson-1');
    // The claims themselves live on the review screen, never here.
    expect(screen.queryByText(claimItem().location.quote)).not.toBeInTheDocument();
    expect(screen.queryByText(/failed/i)).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Retry lesson preparation' })).not.toBeInTheDocument();
    await userEvent.click(within(region).getByRole('button', { name: 'Review' }));
    expect(onReview).toHaveBeenCalledWith('program-1', 'lesson-1');
    unmount(); client.clear();
  });

  it('counts statements per state while preparation runs, in the review\'s words', async () => {
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [{ ...job, activity: {
      phase: 'repair', phaseStartedAt: Date.now(), lastActivityAt: Date.now(), lastCheckpointAt: Date.now(),
      lessonTitle: 'Understanding observations', modelName: 'Test model', modelRunning: true,
      responseCharacters: 0, modelAttempt: 1, verificationPass: 3, checksCompleted: 115,
      checksTotal: 115, checksReused: 0, newReferences: null,
      claims: { unchecked: 0, searching: 0, repairing: 2, waiting: 5, verified: 108, resolvedByYou: 0 }, recentSteps: [],
    } }] } });
    const { client, unmount } = show();
    await screen.findByRole('status');
    await openDetails();
    expect(screen.getByText('5 statements need you · 108 verified · 2 being checked')).toBeVisible();
    expect(screen.queryByText(/gives up on a claim/)).not.toBeInTheDocument();
    unmount(); client.clear();
  });

  it('names a re-check against new references, and keeps the research step to the checks that finished', async () => {
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [{ ...job, activity: {
      phase: 'evidence', phaseStartedAt: Date.now(), lastActivityAt: Date.now(), lastCheckpointAt: Date.now(),
      lessonTitle: 'Tool use', modelName: 'Test model', modelRunning: true,
      responseCharacters: 0, modelAttempt: 1, verificationPass: 14, checksCompleted: 8,
      checksTotal: 89, checksReused: 8, newReferences: 72,
      claims: { unchecked: 0, searching: 81, repairing: 0, waiting: 3, verified: 5, resolvedByYou: 0 }, recentSteps: [],
    } }] } });
    const { client, unmount } = show();
    await screen.findByRole('status');
    await openDetails();
    expect(screen.getByText('Re-checking 89 statements against 72 new references')).toBeVisible();
    expect(screen.getByText('Still to re-check')).toBeVisible();
    expect(screen.getByText('3 statements need you · 5 verified · 81 being checked')).toBeVisible();
    expect(screen.queryByText(/being repaired/)).not.toBeInTheDocument();
    unmount(); client.clear();
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [{ ...job, activity: {
      phase: 'research', phaseStartedAt: Date.now(), lastActivityAt: Date.now(), lastCheckpointAt: Date.now(),
      lessonTitle: 'Tool use', modelName: 'Test model', modelRunning: false,
      responseCharacters: 0, modelAttempt: 1, verificationPass: 14, checksCompleted: 89,
      checksTotal: 89, checksReused: 8, newReferences: null, claims: null, recentSteps: [],
    } }] } });
    const view = show();
    await screen.findByRole('status');
    await openDetails();
    expect(await screen.findByText('89 / 89 checked')).toBeVisible();
    expect(screen.getByText('Saved checks reused')).toBeVisible();
    expect(screen.queryByText(/sent back/i)).not.toBeInTheDocument();
    view.unmount(); view.client.clear();
  });

  it('shows a lesson held only by an audit stop as waiting, never "0 statements", with Review', async () => {
    api.plan.mockResolvedValue({ ok: true, data: { jobs: [{ ...job, status: 'completed', heldLessonIds: ['lesson-1'], progressMessage: 'Needs your review: 0 statements', finishedAt: Date.now() - 1_000 }] } });
    api.review.mockResolvedValue({ ok: true, data: review([], { stopReason: { code: 'verifier_unset', audit: true, message: 'Audit cannot run: no Verifier model is set.', fix: 'Choose one in Settings → Models & AI → Models & Roles, or turn the audit off for this course.', at: 1, request: null } }) });
    const { client, unmount } = show(vi.fn());
    expect(await screen.findByText('— waiting for the independent check')).toBeVisible();
    expect(screen.queryByText(/0 statements/)).not.toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Review' })).toBeEnabled();
    unmount(); client.clear();
  });
});
