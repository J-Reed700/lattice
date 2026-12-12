import { act, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { JOB_STATUS_EVENT } from '@/features/jobs/api';
import { useToastStore } from '@/stores/toastStore';
import { jobFixture } from '@/tests/fixtures/jobs';
import { renderWithApi } from '@/tests/renderWithApi';

import { failed, ok } from '../../__tests__/fixtures';
import { ReviewChatPass } from '../ReviewChatPass';

const mocks = vi.hoisted(() => ({
  apiCall: vi.fn(),
  listeners: new Map<string, Set<(event: { payload: unknown }) => void>>(),
}));
vi.mock('@/shared/ipc/transport', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/shared/ipc/transport')>()),
  apiCall: mocks.apiCall,
}));
vi.mock('@tauri-apps/api/event', () => ({
  listen: vi.fn((name: string, handler: (event: { payload: unknown }) => void) => {
    const handlers = mocks.listeners.get(name) ?? new Set();
    handlers.add(handler);
    mocks.listeners.set(name, handlers);
    return Promise.resolve(() => handlers.delete(handler));
  }),
}));

const pass = (overrides: Parameters<typeof jobFixture>[0] = {}) =>
  jobFixture({ id: 'j1', kind: 'git_review.pass', subjectId: 'r1', progressMessage: 'Read 3 of 12 files', ...overrides });

const report = (job: ReturnType<typeof pass>) =>
  act(() => {
    for (const handler of mocks.listeners.get(JOB_STATUS_EVENT) ?? []) handler({ payload: job });
  });

beforeEach(() => {
  vi.clearAllMocks();
  mocks.listeners.clear();
  mocks.apiCall.mockResolvedValue(ok([]));
  useToastStore.setState({ toasts: [] });
});

describe('the background review line above the composer', () => {
  it('is nothing while no pass is reading this review', async () => {
    mocks.apiCall.mockResolvedValue(ok([pass({ subjectId: 'r2' }), pass({ id: 'j0', status: 'completed' })]));
    const { container } = renderWithApi(<ReviewChatPass reviewId="r1" />);
    await waitFor(() => expect(mocks.apiCall).toHaveBeenCalledWith('list_jobs', { kinds: ['git_review.pass'] }));
    await act(async () => {});
    expect(container).toBeEmptyDOMElement();
  });

  it('says how far a pass that was already reading has got, then follows it and goes when it ends', async () => {
    mocks.apiCall.mockResolvedValue(ok([pass()]));
    const { container } = renderWithApi(<ReviewChatPass reviewId="r1" />);
    expect(await screen.findByRole('status')).toHaveTextContent('Review with AI · Read 3 of 12 files');

    report(pass({ progressMessage: 'Read 7 of 12 files', revision: 1 }));
    await waitFor(() => expect(screen.getByRole('status')).toHaveTextContent('Review with AI · Read 7 of 12 files'));

    report(pass({ status: 'completed', revision: 2 }));
    await waitFor(() => expect(container).toBeEmptyDOMElement());
  });

  it('says that a pass is waiting for its turn', async () => {
    mocks.apiCall.mockResolvedValue(ok([pass({ status: 'pending', progressMessage: 'Waiting for its turn' })]));
    renderWithApi(<ReviewChatPass reviewId="r1" />);
    expect(await screen.findByRole('status')).toHaveTextContent('Review with AI is waiting for its turn');
  });

  it('cancels the pass by its job', async () => {
    const user = userEvent.setup();
    mocks.apiCall.mockResolvedValue(ok([pass()]));
    const gitReviewCancelAiPass = vi.fn().mockResolvedValue(ok(null));
    renderWithApi(<ReviewChatPass reviewId="r1" />, { gitReviewCancelAiPass });
    await user.click(await screen.findByRole('button', { name: 'Cancel' }));
    expect(gitReviewCancelAiPass).toHaveBeenCalledWith('j1');
  });

  it('says what the backend said when it cannot cancel', async () => {
    const user = userEvent.setup();
    mocks.apiCall.mockResolvedValue(ok([pass()]));
    renderWithApi(<ReviewChatPass reviewId="r1" />, {
      gitReviewCancelAiPass: vi.fn().mockResolvedValue(failed("That isn't a review with AI.")),
    });
    await user.click(await screen.findByRole('button', { name: 'Cancel' }));
    await waitFor(() =>
      expect(useToastStore.getState().toasts.map(({ title, message }) => ({ title, message }))).toEqual([
        { title: "Couldn't cancel the review", message: "That isn't a review with AI." },
      ]),
    );
  });
});
