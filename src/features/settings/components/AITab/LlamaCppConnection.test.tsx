import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { LlamaCppConnection } from './LlamaCppConnection';

const h = vi.hoisted(() => ({
  llm: {
    llmSettings: null as null | Record<string, unknown>,
    isLoading: false,
    authValueSet: { ollama: false, llamaCpp: false },
    authValueStatus: 'ready' as 'loading' | 'error' | 'ready',
    saveLlmUpdates: vi.fn(),
    saveAuthHeaderValue: vi.fn(),
    reload: vi.fn(),
  },
  toast: { success: vi.fn(), error: vi.fn() },
  probe: vi.fn(),
}));

vi.mock('./useLlmSettings', () => ({ useLlmSettings: () => h.llm }));
vi.mock('@/stores/toastStore', () => ({ toast: h.toast }));
vi.mock('@/features/settings/hooks/connectionProbes', () => ({
  probeLlamaCppServer: (...args: unknown[]) => h.probe(...args),
}));

describe('LlamaCppConnection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    h.llm.authValueSet = { ollama: false, llamaCpp: false };
    h.llm.authValueStatus = 'ready';
    h.llm.saveLlmUpdates.mockResolvedValue(true);
    h.llm.saveAuthHeaderValue.mockResolvedValue(true);
    h.llm.llmSettings = {
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen',
        authHeaderName: '',
      },
    };
  });

  it('shows Clear header and inline warning when header name is saved without a Keychain value', async () => {
    h.llm.llmSettings = {
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen',
        authHeaderName: 'Authorization',
      },
    };
    h.llm.authValueSet = { ollama: false, llamaCpp: false };

    render(<LlamaCppConnection />);

    expect(
      screen.getByText('Auth header name is saved without a value in Keychain. Enter a value or click Clear header.'),
    ).toBeInTheDocument();
    const clearButton = screen.getByRole('button', { name: 'Clear header' });
    fireEvent.click(clearButton);

    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        llamaCpp: { url: 'http://localhost:8080', model: 'qwen', authHeaderName: '' },
      }),
    );
    expect(h.llm.saveAuthHeaderValue).toHaveBeenCalledWith('llamaCpp', null);
  });

  it('hides Clear header and warning when neither header name nor Keychain value is set', () => {
    render(<LlamaCppConnection />);
    expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
    expect(
      screen.queryByText('Auth header name is saved without a value in Keychain. Enter a value or click Clear header.'),
    ).not.toBeInTheDocument();
  });

  it('does not show broken-header warning or Clear header while Keychain status is loading or errored', async () => {
    h.llm.llmSettings = {
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen',
        authHeaderName: 'Authorization',
      },
    };
    h.llm.authValueSet = { ollama: false, llamaCpp: false };
    h.llm.authValueStatus = 'loading';

    const { rerender } = render(<LlamaCppConnection />);
    expect(
      screen.queryByText('Auth header name is saved without a value in Keychain. Enter a value or click Clear header.'),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
    expect(screen.getByText('Checking Keychain for the saved header value…')).toBeInTheDocument();

    h.llm.authValueStatus = 'error';
    rerender(<LlamaCppConnection />);
    expect(
      screen.queryByText('Auth header name is saved without a value in Keychain. Enter a value or click Clear header.'),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
    expect(screen.getByText('Couldn’t check Keychain status. Saved header settings are preserved.')).toBeInTheDocument();

    // Updating URL/model while Keychain status is unavailable still saves cleanly.
    fireEvent.change(screen.getByLabelText('llama.cpp URL'), { target: { value: 'http://localhost:9090' } });
    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        llamaCpp: { url: 'http://localhost:9090', model: 'qwen', authHeaderName: 'Authorization' },
      }),
    );
  });

  it('shows all discovered models from a multi-model server and preserves them while editing the model field', async () => {
    h.llm.llmSettings = {
      llamaCpp: {
        url: 'https://llama.vaulltt.org',
        model: '',
        authHeaderName: 'Authorization',
      },
    };
    h.llm.authValueSet = { ollama: false, llamaCpp: true };
    h.probe.mockResolvedValueOnce({
      ok: true,
      data: {
        endpoint: '/v1/chat/completions',
        models: ['qwen4-35b-a3b-ud-q6_k_xl', 'qwen3.8-27b-ud-q4_k_xl', 'qwen3.8-flash-next'],
      },
    });

    render(<LlamaCppConnection />);
    fireEvent.click(screen.getByRole('button', { name: 'Test llama.cpp connection' }));

    await waitFor(() =>
      expect(screen.getByRole('group', { name: 'Models reported by llama.cpp server' })).toBeInTheDocument(),
    );
    expect(screen.getByRole('button', { name: 'qwen4-35b-a3b-ud-q6_k_xl' })).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: 'qwen3.8-27b-ud-q4_k_xl' })).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByRole('button', { name: 'qwen3.8-flash-next' })).toHaveAttribute('aria-pressed', 'false');

    // Editing the model text box must not wipe the discovered models list.
    fireEvent.change(screen.getByLabelText('llama.cpp model'), { target: { value: '' } });
    expect(screen.getByRole('button', { name: 'qwen3.8-flash-next' })).toBeInTheDocument();

    // Clicking another discovered model selects it and saves it.
    fireEvent.click(screen.getByRole('button', { name: 'qwen3.8-27b-ud-q4_k_xl' }));
    expect(screen.getByLabelText('llama.cpp model')).toHaveValue('qwen3.8-27b-ud-q4_k_xl');
    expect(screen.getByRole('button', { name: 'qwen3.8-27b-ud-q4_k_xl' })).toHaveAttribute('aria-pressed', 'true');

    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        llamaCpp: {
          url: 'https://llama.vaulltt.org',
          model: 'qwen3.8-27b-ud-q4_k_xl',
          authHeaderName: 'Authorization',
        },
      }),
    );
  });
});
