import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { UtilityModelNotice } from '@/features/chat/components/UtilityModelNotice';
import type { ModelRef } from '@/lib/bindings';

const mocks = vi.hoisted(() => ({ models: vi.fn(), downloaded: vi.fn(), settings: vi.fn() }));
vi.mock('@/features/settings/hooks/useSettingsQuery', () => ({ useSettingsQuery: mocks.settings }));
vi.mock('@/features/model/hooks/useDownloadedModels', () => ({ useDownloadedModels: mocks.models }));
vi.mock('@/lib/api', () => ({ default: { isModelDownloaded: mocks.downloaded } }));

function show() {
  render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <MemoryRouter><UtilityModelNotice /></MemoryRouter>
  </QueryClientProvider>);
}

describe('UtilityModelNotice', () => {
  beforeEach(() => {
    vi.resetAllMocks();
    localStorage.clear();
    mocks.settings.mockReturnValue({ data: { llm: { utilityModel: null } }, isPending: false, error: null });
  });

  it('explains unavailable utility planning and links directly to the catalog', () => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    show();
    expect(screen.getByRole('status')).toHaveTextContent('Using basic document search');
    expect(screen.getByRole('link')).toHaveAttribute('href', '/settings?tab=models');
  });

  it('does not mistake a remote utility model for a missing download', () => {
    mocks.models.mockReturnValue({ downloadedModels: [{ model_id: 'remote', backend: 'ollama', is_active_for_utility: true }], isLoading: false });
    show();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    expect(mocks.downloaded).not.toHaveBeenCalled();
  });

  it('reports a local model whose file is no longer ready', async () => {
    mocks.models.mockReturnValue({ downloadedModels: [{ model_id: 'local', model_name: 'Utility', backend: 'local', is_active_for_utility: true }], isLoading: false });
    mocks.downloaded.mockResolvedValue({ ok: true, data: false });
    show();
    expect(await screen.findByRole('status')).toHaveTextContent('missing or incomplete');
  });

  it('reports status errors without claiming a model is missing', () => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: 'Offline' });
    show();
    expect(screen.getByRole('status')).toHaveTextContent('availability could not be checked');
  });

  it.each<ModelRef>([
    { kind: 'llama_cpp', model: 'remote.gguf' },
    { kind: 'cloud', provider: 'anthropic', model: 'utility-test-model' },
  ])('shows no warning when Settings save %j as the utility model', (utilityModel) => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    mocks.settings.mockReturnValue({ data: { llm: { utilityModel } }, isPending: false, error: null });
    show();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('trusts the utility model saved in Settings over a leftover flag on a downloaded model', async () => {
    mocks.models.mockReturnValue({ downloadedModels: [{ model_id: 'local', model_name: 'Old utility', backend: 'local', is_active_for_utility: true }], isLoading: false, error: null });
    mocks.settings.mockReturnValue({ data: { llm: { utilityModel: { kind: 'llama_cpp', model: 'remote.gguf' } } }, isPending: false, error: null });
    mocks.downloaded.mockResolvedValue({ ok: true, data: false });
    show();
    await act(async () => {});
    expect(mocks.downloaded).not.toHaveBeenCalled();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('shows nothing while Settings are still loading', () => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    mocks.settings.mockReturnValue({ data: undefined, isPending: true, error: null });
    show();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('says availability could not be checked when Settings fail to load', () => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    mocks.settings.mockReturnValue({ data: undefined, isPending: false, error: new Error('settings offline') });
    show();
    expect(screen.getByRole('status')).toHaveTextContent('availability could not be checked');
  });

  it('can be dismissed cleanly', () => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    show();
    expect(screen.getByRole('status')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss utility model notice' }));
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('stays dismissed when Chat is opened again, until it has something else to say', async () => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    show();
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss utility model notice' }));
    cleanup();

    show();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    cleanup();

    mocks.models.mockReturnValue({ downloadedModels: [{ model_id: 'local', model_name: 'Utility', backend: 'local', is_active_for_utility: true }], isLoading: false });
    mocks.downloaded.mockResolvedValue({ ok: true, data: false });
    show();
    expect(await screen.findByRole('status')).toHaveTextContent('missing or incomplete');
  });

  it('keeps a notice dismissed through a failed check that was dismissed too', () => {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const view = () => <QueryClientProvider client={client}><MemoryRouter><UtilityModelNotice /></MemoryRouter></QueryClientProvider>;
    const dismiss = () => fireEvent.click(screen.getByRole('button', { name: 'Dismiss utility model notice' }));
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    const { rerender } = render(view());
    dismiss();

    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: 'Offline' });
    rerender(view());
    dismiss();
    expect(screen.queryByRole('status')).not.toBeInTheDocument();

    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: null });
    rerender(view());
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
  });

  it('reports a failed check again even after it was dismissed', () => {
    mocks.models.mockReturnValue({ downloadedModels: [], isLoading: false, error: 'Offline' });
    show();
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss utility model notice' }));
    cleanup();

    show();
    expect(screen.getByRole('status')).toHaveTextContent('availability could not be checked');
  });
});
