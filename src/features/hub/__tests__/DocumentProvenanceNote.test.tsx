import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { DocumentProvenanceNote } from '@/features/hub/components/DocumentProvenanceNote';
import type { HubDocumentProvenanceDto } from '@/lib/bindings';
import { createVaultAPIMock } from '@/tests/mocks/latticeApiMock';

function renderNote(origin: Partial<HubDocumentProvenanceDto> | null) {
  const hubGetDocumentProvenance = vi.fn().mockResolvedValue({
    ok: true,
    data: origin && {
      documentId: 'd1', instanceId: 'laptop', clientId: 'c1', clientName: 'Claude Code', trust: 'client',
      observedAt: '2026-12-20T12:00:00Z', ...origin,
    },
  });
  const api = Object.assign(createVaultAPIMock(), { hubGetDocumentProvenance });
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <ApiProvider client={api as never}>
        <DocumentProvenanceNote documentId="d1" />
      </ApiProvider>
    </QueryClientProvider>,
  );
  return hubGetDocumentProvenance;
}

describe('DocumentProvenanceNote', () => {
  it('names the app that added the document', async () => {
    renderNote({});
    expect(await screen.findByText(/Added by Claude Code on /)).toBeInTheDocument();
    expect(screen.queryByText('From an untrusted source')).not.toBeInTheDocument();
  });

  it('warns about an untrusted source, and copes with a client that no longer exists', async () => {
    renderNote({ clientId: null, clientName: null, trust: 'untrusted' });
    expect(await screen.findByText(/Added through the Memory Hub/)).toBeInTheDocument();
    expect(screen.getByText('From an untrusted source')).toBeInTheDocument();
  });

  it('shows nothing for a document added on this device', async () => {
    const read = renderNote(null);
    await waitFor(() => expect(read).toHaveBeenCalledWith('d1'));
    expect(screen.queryByRole('region', { name: 'Document origin' })).not.toBeInTheDocument();
  });
});
