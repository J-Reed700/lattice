import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { createTestApi } from '@/tests/apiClient';

import { useClearCacheMutation } from './useClearCacheMutation';

describe('useClearCacheMutation', () => {
  it('invalidates cached search queries when clearCache succeeds', async () => {
    const client = new QueryClient();
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    const api = createTestApi({ clearCache: vi.fn().mockResolvedValue({ ok: true, data: null }) });
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>
        <ApiProvider client={api}>{children}</ApiProvider>
      </QueryClientProvider>
    );

    const { result } = renderHook(() => useClearCacheMutation(), { wrapper });
    await act(() => result.current.mutateAsync());

    expect(invalidate).toHaveBeenCalledWith({ queryKey: ['search'] });
  });

  it('does not invalidate search queries when clearCache fails', async () => {
    const client = new QueryClient();
    const invalidate = vi.spyOn(client, 'invalidateQueries');
    const api = createTestApi({ clearCache: vi.fn().mockResolvedValue({ ok: false, error: 'locked' }) });
    const wrapper = ({ children }: { children: ReactNode }) => (
      <QueryClientProvider client={client}>
        <ApiProvider client={api}>{children}</ApiProvider>
      </QueryClientProvider>
    );

    const { result } = renderHook(() => useClearCacheMutation(), { wrapper });
    await act(() => result.current.mutateAsync());

    expect(invalidate).not.toHaveBeenCalled();
  });
});
