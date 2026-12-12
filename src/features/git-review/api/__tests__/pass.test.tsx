import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import type * as Wire from '@/lib/bindings';
import { createTestApi } from '@/tests/apiClient';

import { failed, ok } from '../../__tests__/fixtures';
import { EMPTY_FILTER } from '../../model/filter';
import { PASS_JOB_KIND, useCancelAiPass, useStartAiPass } from '../pass';

let client: QueryClient;
let api: ApiClient;
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={client}>
    <ApiProvider client={api}>{children}</ApiProvider>
  </QueryClientProvider>
);

beforeEach(() => {
  client = new QueryClient({ defaultOptions: { queries: { retry: false }, mutations: { retry: false } } });
});

describe('asking for a review with AI', () => {
  it('names the jobs runtime\'s kind for the pass', () => {
    expect(PASS_JOB_KIND).toBe('git_review.pass');
  });

  it('hands over the filter and the chat, and answers with what the backend decided', async () => {
    const decided: Wire.AiPassDto = { mode: 'job', files: 45, notCovered: 3, jobId: 'j1', verify: true };
    const gitReviewStartAiPass = vi.fn().mockResolvedValue(ok(decided));
    api = createTestApi({ gitReviewStartAiPass });
    const { result } = renderHook(() => useStartAiPass(), { wrapper });
    await act(async () => {
      expect(await result.current.mutateAsync({ reviewId: 'r1', filter: EMPTY_FILTER, conversationId: 'c1' })).toEqual(decided);
    });
    expect(gitReviewStartAiPass).toHaveBeenCalledWith('r1', EMPTY_FILTER, 'c1', undefined);

    await act(async () => {
      await result.current.mutateAsync({ reviewId: 'r1', filter: EMPTY_FILTER, conversationId: 'c1', verify: false });
    });
    expect(gitReviewStartAiPass).toHaveBeenLastCalledWith('r1', EMPTY_FILTER, 'c1', false);
  });

  it('says what the backend said when it refuses', async () => {
    api = createTestApi({ gitReviewStartAiPass: vi.fn().mockResolvedValue(failed('Review with AI is already reading this review.')) });
    const { result } = renderHook(() => useStartAiPass(), { wrapper });
    await act(async () => {
      await expect(
        result.current.mutateAsync({ reviewId: 'r1', filter: EMPTY_FILTER, conversationId: 'c1' }),
      ).rejects.toThrow('Review with AI is already reading this review.');
    });
  });
});

describe('cancelling a background review', () => {
  it('cancels it by its job', async () => {
    const gitReviewCancelAiPass = vi.fn().mockResolvedValue(ok(null));
    api = createTestApi({ gitReviewCancelAiPass });
    const { result } = renderHook(() => useCancelAiPass(), { wrapper });
    await act(async () => {
      await result.current.mutateAsync('j1');
    });
    expect(gitReviewCancelAiPass).toHaveBeenCalledWith('j1');
  });

  it('says what the backend said when it cannot', async () => {
    api = createTestApi({ gitReviewCancelAiPass: vi.fn().mockResolvedValue(failed('That isn\'t a review with AI.')) });
    const { result } = renderHook(() => useCancelAiPass(), { wrapper });
    await act(async () => {
      await expect(result.current.mutateAsync('j9')).rejects.toThrow('That isn\'t a review with AI.');
    });
  });
});
