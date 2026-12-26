import type { ReactElement } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type { JobDto } from '@/lib/bindings';
import { learningExerciseSessionsKey } from '@/shared/queryKeys/learningQueryKeys';

import { sessionApi } from '../../../session/sessionApi';
import { resetCodingBuildStore } from '../codingBuildStore';
import { CodingEntry, type CodingBuildChoice } from '../CodingEntry';
import { programApi } from '../programApi';
import { programSession } from './fixtures';

vi.mock('@/lib/api', () => {
  let count = 0;
  return { newId: () => `id-${++count}`, unwrap: <T,>(value: T) => value, default: {}, VaultAPI: {} };
});

vi.mock('../programApi', () => ({ programApi: { startBuild: vi.fn() } }));
vi.mock('../../../session/sessionApi', () => ({ sessionApi: { startSession: vi.fn() } }));

const subscribers = new Set<(job: JobDto) => void>();
vi.mock('@/shared/jobs/jobs', () => ({
  listJobs: async () => [],
  useJobStatus: (subscriber: (job: JobDto) => void) => {
    subscribers.add(subscriber);
  },
  onJobStatus: (subscriber: (job: JobDto) => void) => {
    subscribers.add(subscriber);
    return () => {
      subscribers.delete(subscriber);
    };
  },
}));

const choice: CodingBuildChoice = {
  form: 'build',
  setting: 'mock',
  language: 'python',
  difficulty: 'easy',
  budgetSeconds: 1200,
};

function job(overrides: Partial<JobDto>): JobDto {
  return {
    id: 'job-1',
    kind: 'learning.practice_build',
    subjectId: 'program-1',
    status: 'running',
    progressCurrent: 1,
    progressTotal: 3,
    progressMessage: '',
    activity: null,
    resultRef: null,
    errorCode: null,
    error: null,
    retryOfJobId: null,
    retryCount: 0,
    retryNotBefore: null,
    createdAt: 1,
    startedAt: 1,
    finishedAt: null,
    revision: 0,
    ...overrides,
  };
}

function publish(next: JobDto) {
  act(() => {
    for (const subscriber of [...subscribers]) subscriber(next);
  });
}

function renderWithQuery(ui: ReactElement, client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } })) {
  return {
    client,
    ...render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>),
  };
}

describe('CodingEntry', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    resetCodingBuildStore();
    subscribers.clear();
    vi.mocked(programApi.startBuild).mockResolvedValue({ jobId: 'job-1' });
    vi.mocked(sessionApi.startSession).mockResolvedValue(programSession({ sessionId: 'session-9' }));
  });

  it('starts the build with the choice and names the three steps behind a progress bar', async () => {
    renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={vi.fn()} onCancel={vi.fn()} />);
    await waitFor(() =>
      expect(programApi.startBuild).toHaveBeenCalledWith(
        expect.objectContaining({ programId: 'program-1', form: 'build', language: 'python', difficulty: 'easy' }),
      ),
    );
    expect(screen.getByRole('progressbar')).toBeInTheDocument();
    expect(screen.getByText('Writing the problem')).toBeInTheDocument();
    expect(screen.getByText('Proving it')).toBeInTheDocument();
    expect(screen.getByText('Saving')).toBeInTheDocument();
  });

  it('starts the session with the built activity, invalidates exercise sessions, and hands over its id', async () => {
    const onReady = vi.fn();
    const client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
    const invalidateSpy = vi.spyOn(client, 'invalidateQueries');
    renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={onReady} onCancel={vi.fn()} />, client);
    await waitFor(() => expect(programApi.startBuild).toHaveBeenCalled());

    publish(job({ status: 'completed', progressCurrent: 3, resultRef: 'activity-7' }));
    await waitFor(() => expect(onReady).toHaveBeenCalledWith('session-9'));
    expect(sessionApi.startSession).toHaveBeenCalledWith(
      expect.objectContaining({ programId: 'program-1', activityId: 'activity-7', setting: 'mock', budgetSeconds: 1200 }),
    );
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: learningExerciseSessionsKey('program-1') });
  });

  it('shows a failed build with Try again, which builds anew', async () => {
    const user = userEvent.setup();
    renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={vi.fn()} onCancel={vi.fn()} />);
    await waitFor(() => expect(programApi.startBuild).toHaveBeenCalledTimes(1));

    publish(job({ status: 'failed', error: 'The reference failed a case.' }));
    expect(await screen.findByText('The reference failed a case.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Try again' }));
    await waitFor(() => expect(programApi.startBuild).toHaveBeenCalledTimes(2));
  });

  it('cancels', async () => {
    const user = userEvent.setup();
    const onCancel = vi.fn();
    renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={vi.fn()} onCancel={onCancel} />);
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onCancel).toHaveBeenCalled();
  });

  it('retries only the session start when it fails after the build completed', async () => {
    const user = userEvent.setup();
    vi.mocked(sessionApi.startSession)
      .mockRejectedValueOnce(new Error('The session could not start.'))
      .mockResolvedValue(programSession({ sessionId: 'session-9' }));
    const onReady = vi.fn();
    renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={onReady} onCancel={vi.fn()} />);
    await waitFor(() => expect(programApi.startBuild).toHaveBeenCalledTimes(1));

    publish(job({ status: 'completed', progressCurrent: 3, resultRef: 'activity-7' }));
    expect(await screen.findByText('The session could not start.')).toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Try again' }));

    await waitFor(() => expect(onReady).toHaveBeenCalledWith('session-9'));
    expect(programApi.startBuild).toHaveBeenCalledTimes(1);
    expect(sessionApi.startSession).toHaveBeenCalledTimes(2);
    const [first, second] = vi.mocked(sessionApi.startSession).mock.calls.map(([request]) => request);
    expect(second.operationId).toBe(first.operationId);
    expect(second.activityId).toBe('activity-7');
  });

  it('reattaches to an in-flight coding build after unmount and remount without spawning a duplicate build', async () => {
    const view1 = renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={vi.fn()} onCancel={vi.fn()} />);
    await waitFor(() => expect(programApi.startBuild).toHaveBeenCalledTimes(1));

    publish(job({ status: 'running', progressCurrent: 2 }));
    expect(screen.getByText('Writing the problem').closest('li')).toHaveTextContent('Done');
    expect(screen.getByText('Proving it').closest('li')).toHaveTextContent('Done');
    view1.unmount();

    const onReady = vi.fn();
    renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={onReady} onCancel={vi.fn()} />);
    expect(programApi.startBuild).toHaveBeenCalledTimes(1);
    expect(screen.getByText('Writing the problem').closest('li')).toHaveTextContent('Done');
    expect(screen.getByText('Proving it').closest('li')).toHaveTextContent('Done');

    publish(job({ status: 'completed', progressCurrent: 3, resultRef: 'activity-9' }));
    await waitFor(() => expect(onReady).toHaveBeenCalledWith('session-9'));
    expect(programApi.startBuild).toHaveBeenCalledTimes(1);
  });

  it('fails clearly when completed job lacks resultRef and resumes ready session created while unmounted', async () => {
    const view1 = renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={vi.fn()} onCancel={vi.fn()} />);
    await waitFor(() => expect(programApi.startBuild).toHaveBeenCalledTimes(1));
    publish(job({ status: 'completed', progressCurrent: 3, resultRef: null, error: null }));
    expect(await screen.findByText('The built problem could not be opened.')).toBeVisible();
    view1.unmount();

    resetCodingBuildStore();
    let resolveStart!: (value: ReturnType<typeof programSession>) => void;
    vi.mocked(sessionApi.startSession).mockImplementationOnce(() => new Promise((r) => { resolveStart = r; }));

    const view2 = renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={vi.fn()} onCancel={vi.fn()} />);
    await waitFor(() => expect(programApi.startBuild).toHaveBeenCalledTimes(2));
    publish(job({ id: 'job-1', status: 'completed', progressCurrent: 3, resultRef: 'activity-10' }));
    await waitFor(() => expect(sessionApi.startSession).toHaveBeenCalledTimes(1));
    view2.unmount();

    await act(async () => {
      resolveStart(programSession({ sessionId: 'session-unmounted' }));
    });

    const onReady = vi.fn();
    renderWithQuery(<CodingEntry programId="program-1" choice={choice} onReady={onReady} onCancel={vi.fn()} />);
    await waitFor(() => expect(onReady).toHaveBeenCalledWith('session-unmounted'));
  });
});
