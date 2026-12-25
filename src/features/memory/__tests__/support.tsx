import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen } from '@testing-library/react';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { MemoryWorkspace } from '@/features/memory/components/MemoryWorkspace';
import type { MemoryCatalogItemDto, MemoryCatalogRequestDto } from '@/lib/bindings';
import { createVaultAPIMock } from '@/tests/mocks/latticeApiMock';

export const memory = (
  overrides: Partial<MemoryCatalogItemDto> & { id: string; label: string },
): MemoryCatalogItemDto => ({
  conversationId: 'conv_1',
  conversationTitle: 'Planning',
  isSystemLedger: false,
  kind: 'user_fact',
  state: 'active',
  scope: 'personal',
  spaceId: null,
  spaceName: null,
  spaceSensitivity: 'personal',
  origin: 'chat_extracted',
  learnedAt: '2026-12-20T10:00:00Z',
  validFrom: null,
  validUntil: null,
  verifiedAt: null,
  forgotten: false,
  supersededBy: null,
  evidence: [],
  ...overrides,
});

export const ok = <T,>(data: T) => vi.fn().mockResolvedValue({ ok: true, data });
export const refuse = (error: string) => vi.fn().mockResolvedValue({ ok: false, error });

/** A catalog that answers searches by substring, one page at a time. */
export const catalogOf = (items: MemoryCatalogItemDto[], pageSize = 100) =>
  vi.fn(async (request: MemoryCatalogRequestDto) => {
    const found = items.filter((item) => item.label.toLowerCase().includes((request.text ?? '').toLowerCase()));
    const start = Number(request.cursor ?? 0);
    const end = start + pageSize;
    return {
      ok: true as const,
      data: { items: found.slice(start, end), nextCursor: end < found.length ? String(end) : null },
    };
  });

export const rowLabels = () => screen.getAllByTestId('memory-catalog-row').map((row) => row.textContent);

export function renderWorkspace(overrides?: Partial<ReturnType<typeof createVaultAPIMock>>) {
  const api = Object.assign(createVaultAPIMock(), overrides);
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  // The composer blocks navigation while it holds typed text, which takes a data router.
  const router = createMemoryRouter(
    [
      { path: '/memory', element: <MemoryWorkspace /> },
      { path: '*', element: <p>Elsewhere</p> },
    ],
    { initialEntries: ['/memory'] },
  );
  const utils = render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={api as never}>
        <RouterProvider router={router} />
      </ApiProvider>
    </QueryClientProvider>,
  );
  return { ...utils, api, queryClient, router };
}
