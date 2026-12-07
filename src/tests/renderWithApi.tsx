import type { ReactElement, ReactNode } from 'react';

import { render } from '@testing-library/react';

import { ApiProvider, type ApiClient } from '@/contexts/ApiContext';
import { createTestApi } from '@/tests/apiClient';
import { createQueryWrapper } from '@/tests/renderWithQueryClient';

/**
 * A wrapper that provides what the app does: a fresh query cache, and `api` as
 * the backend wherever it differs from the test adapter.
 */
export function apiWrapper(api: Partial<ApiClient> = {}) {
  const backend = createTestApi(api);
  const QueryWrapper = createQueryWrapper();
  return function ApiWrapper({ children }: { children: ReactNode }) {
    return (
      <ApiProvider client={backend}>
        <QueryWrapper>{children}</QueryWrapper>
      </ApiProvider>
    );
  };
}

/** Renders `ui` inside `apiWrapper`. */
export function renderWithApi(ui: ReactElement, api: Partial<ApiClient> = {}) {
  return render(ui, { wrapper: apiWrapper(api) });
}
