import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { renderHook, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as Wire from '@/lib/bindings';

import { usePracticeDue, usePracticeFit, usePracticeProfile } from './usePracticeData';

const api = vi.hoisted(() => ({ getFit: vi.fn(), checkFit: vi.fn(), getProfile: vi.fn(), due: vi.fn() }));
vi.mock('./practiceHomeApi', () => ({ practiceHomeApi: api }));

const fit = (...fits: Wire.KindFit[]): Wire.PracticeFitDto => ({
  kinds: fits.map((state, at) => ({ kind: `kind-${at}`, fit: state, reason: null })),
});

function createWrapper() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return ({ children }: { children: ReactNode }) => <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

function run(programId = 'course-1') {
  return renderHook(() => usePracticeFit(programId), { wrapper: createWrapper() });
}

beforeEach(() => {
  api.getFit.mockReset();
  api.checkFit.mockReset();
  api.getProfile.mockReset();
  api.due.mockReset();
});

describe('usePracticeFit', () => {
  it('asks for the check while any kind is checking', async () => {
    api.getFit.mockResolvedValue(fit('fits', 'checking'));
    api.checkFit.mockResolvedValue(fit('fits', 'does_not_fit'));
    const { result } = run();
    await waitFor(() => expect(result.current.fit).toEqual(fit('fits', 'does_not_fit')));
    expect(api.checkFit).toHaveBeenCalledWith('course-1');
  });

  it('does not ask when every kind is decided', async () => {
    api.getFit.mockResolvedValue(fit('fits', 'does_not_fit'));
    const { result } = run();
    await waitFor(() => expect(result.current.fit).toEqual(fit('fits', 'does_not_fit')));
    expect(api.checkFit).not.toHaveBeenCalled();
  });

  it('does not issue program-scoped queries when programId is empty', () => {
    const wrapper = createWrapper();
    renderHook(() => ({
      fit: usePracticeFit(''),
      profile: usePracticeProfile(''),
      due: usePracticeDue(''),
    }), { wrapper });

    expect(api.getFit).not.toHaveBeenCalled();
    expect(api.getProfile).not.toHaveBeenCalled();
    expect(api.due).not.toHaveBeenCalled();
  });
});
