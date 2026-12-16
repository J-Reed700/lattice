import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { SelfHostedServerSection } from './SelfHostedServerSection';

import type { ServerProtocol } from '../../model/selfHostedServer';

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
  probeSelfHostedServer: (...args: unknown[]) => h.probe(...args),
}));

const renderSection = (protocol: ServerProtocol = 'openai_compat', onProtocolChange = vi.fn()) =>
  render(<SelfHostedServerSection protocol={protocol} onProtocolChange={onProtocolChange} />);

describe('SelfHostedServerSection', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    h.llm.authValueSet = { ollama: false, llamaCpp: false };
    h.llm.authValueStatus = 'ready';
    h.llm.saveLlmUpdates.mockResolvedValue(true);
    h.llm.saveAuthHeaderValue.mockResolvedValue(true);
    h.llm.llmSettings = {
      provider: 'llamacpp',
      model: '',
      ollamaConfigured: false,
      ollamaUrl: 'http://localhost:11434',
      ollamaUtilityModel: '',
      ollamaAuthHeaderName: '',
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen',
        authHeaderName: '',
      },
    };
  });

  // Ported from LlamaCppConnection.test.tsx (1/4)
  it('shows Clear header and inline warning when header name is saved without a Keychain value', async () => {
    h.llm.llmSettings = {
      ...h.llm.llmSettings,
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen',
        authHeaderName: 'Authorization',
      },
    };
    h.llm.authValueSet = { ollama: false, llamaCpp: false };

    renderSection('openai_compat');

    expect(
      screen.getByText(
        'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.',
      ),
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Clear header' }));

    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        llamaCpp: { url: 'http://localhost:8080', model: 'qwen', authHeaderName: '' },
      }),
    );
    expect(h.llm.saveAuthHeaderValue).toHaveBeenCalledWith('llamaCpp', null);
  });

  // Ported from LlamaCppConnection.test.tsx (2/4)
  it('hides Clear header and warning when neither header name nor Keychain value is set', () => {
    renderSection('openai_compat');
    expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
    expect(
      screen.queryByText(
        'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.',
      ),
    ).not.toBeInTheDocument();
  });

  // Ported from LlamaCppConnection.test.tsx (3/4)
  it('does not show broken-header warning or Clear header while Keychain status is loading or errored', async () => {
    h.llm.llmSettings = {
      ...h.llm.llmSettings,
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen',
        authHeaderName: 'Authorization',
      },
    };
    h.llm.authValueSet = { ollama: false, llamaCpp: false };
    h.llm.authValueStatus = 'loading';

    const onProtocolChange = vi.fn();
    const { rerender } = renderSection('openai_compat', onProtocolChange);
    expect(
      screen.queryByText(
        'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.',
      ),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
    expect(screen.getByText('Checking Keychain for the saved header value…')).toBeInTheDocument();

    h.llm.authValueStatus = 'error';
    rerender(
      <SelfHostedServerSection protocol="openai_compat" onProtocolChange={onProtocolChange} />,
    );
    expect(
      screen.queryByText(
        'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.',
      ),
    ).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
    expect(
      screen.getByText('Couldn’t check Keychain status. Saved header settings are preserved.'),
    ).toBeInTheDocument();

    // Updating URL/model while Keychain status is unavailable still saves cleanly.
    fireEvent.change(screen.getByLabelText('Server URL'), {
      target: { value: 'http://localhost:9090' },
    });
    expect(screen.getByText('Unsaved changes')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        llamaCpp: {
          url: 'http://localhost:9090',
          model: 'qwen',
          authHeaderName: 'Authorization',
        },
      }),
    );
  });

  // Ported from LlamaCppConnection.test.tsx (4/4)
  it('shows all discovered models from a multi-model server and preserves them while editing the model field', async () => {
    h.llm.llmSettings = {
      ...h.llm.llmSettings,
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
        protocol: 'openai_compat',
        autoDetected: false,
      },
    });

    renderSection('openai_compat');
    fireEvent.click(screen.getByRole('button', { name: 'Test connection' }));

    await waitFor(() =>
      expect(screen.getByRole('group', { name: 'Models reported by server' })).toBeInTheDocument(),
    );
    expect(screen.getByRole('button', { name: 'qwen4-35b-a3b-ud-q6_k_xl' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
    expect(screen.getByRole('button', { name: 'qwen3.8-27b-ud-q4_k_xl' })).toHaveAttribute(
      'aria-pressed',
      'false',
    );
    expect(screen.getByRole('button', { name: 'qwen3.8-flash-next' })).toHaveAttribute(
      'aria-pressed',
      'false',
    );

    // Editing the model text box must not wipe the discovered models list.
    fireEvent.change(screen.getByLabelText('Model'), { target: { value: '' } });
    expect(screen.getByRole('button', { name: 'qwen3.8-flash-next' })).toBeInTheDocument();

    // Clicking another discovered model selects it and saves it.
    fireEvent.click(screen.getByRole('button', { name: 'qwen3.8-27b-ud-q4_k_xl' }));
    expect(screen.getByLabelText('Model')).toHaveValue('qwen3.8-27b-ud-q4_k_xl');
    expect(screen.getByRole('button', { name: 'qwen3.8-27b-ud-q4_k_xl' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );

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

  it('allows saving a server URL without requiring a model name', async () => {
    h.llm.llmSettings = {
      ...h.llm.llmSettings,
      provider: 'auto',
      llamaCpp: {
        url: 'http://localhost:8080',
        model: '',
        authHeaderName: '',
      },
    };
    renderSection('openai_compat');

    fireEvent.change(screen.getByLabelText('Server URL'), {
      target: { value: 'https://gpu.internal:8000' },
    });
    const saveButton = screen.getByRole('button', { name: 'Save connection' });
    expect(saveButton).toBeEnabled();
    fireEvent.click(saveButton);

    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        llamaCpp: {
          url: 'https://gpu.internal:8000',
          model: '',
          authHeaderName: '',
        },
      }),
    );
  });

  it('protects the active cloud model when editing and saving Ollama under a cloud provider', async () => {
    h.llm.llmSettings = {
      ...h.llm.llmSettings,
      provider: 'openai',
      model: 'gpt-4o',
      ollamaConfigured: true,
      ollamaUrl: 'http://localhost:11434',
      ollamaUtilityModel: '',
      ollamaAuthHeaderName: '',
    };

    renderSection('ollama');

    // Does not render an editable Model input that could overwrite `gpt-4o`
    expect(screen.queryByLabelText('Model')).not.toBeInTheDocument();
    expect(screen.getByText(/Managed by your active cloud provider \(openai\)/)).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Server URL'), {
      target: { value: 'http://nas.local:11434' },
    });
    fireEvent.change(screen.getByLabelText('Utility model'), {
      target: { value: 'qwen3:1.7b' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));

    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        ollamaConfigured: true,
        ollamaUrl: 'http://nas.local:11434',
        ollamaUtilityModel: 'qwen3:1.7b',
        ollamaAuthHeaderName: '',
      }),
    );
    // Explicitly confirm `model` was omitted from the patch
    const patch = h.llm.saveLlmUpdates.mock.calls[0][0] as Record<string, unknown>;
    expect('model' in patch).toBe(false);
  });

  it('requires an explicit Use for chat click to switch active self-hosted provider when another server is configured', async () => {
    h.llm.llmSettings = {
      ...h.llm.llmSettings,
      provider: 'llamacpp',
      ollamaConfigured: true,
      ollamaUrl: 'http://nas.local:11434',
      model: 'qwen3:8b',
      ollamaUtilityModel: '',
      ollamaAuthHeaderName: '',
      llamaCpp: {
        url: 'https://vllm.example.org',
        model: 'Qwen/Qwen3-32B',
        authHeaderName: '',
      },
    };

    renderSection('ollama');

    // Save connection on Ollama saves Ollama ONLY without hijacking provider from llamacpp
    fireEvent.change(screen.getByLabelText('Server URL'), {
      target: { value: 'http://nas2.local:11434' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
        ollamaConfigured: true,
        ollamaUrl: 'http://nas2.local:11434',
        model: 'qwen3:8b',
        ollamaUtilityModel: '',
        ollamaAuthHeaderName: '',
      }),
    );

    // Explicit "Save & use for chat" sets provider: 'ollama'
    fireEvent.click(screen.getByRole('button', { name: 'Save & use for chat' }));
    await waitFor(() =>
      expect(h.llm.saveLlmUpdates).toHaveBeenLastCalledWith({
        provider: 'ollama',
        ollamaConfigured: true,
        ollamaUrl: 'http://nas2.local:11434',
        model: 'qwen3:8b',
        ollamaUtilityModel: '',
        ollamaAuthHeaderName: '',
      }),
    );
  });

  it('defaults to None authentication with no credential inputs and supports API key Bearer auth + URL quick-fill presets', async () => {
    h.probe.mockResolvedValueOnce({
      ok: true,
      data: {
        protocol: 'openai_compat',
        endpoint: '/v1/models',
        models: ['qwen3-14b'],
        autoDetected: false,
      },
    });
    renderSection('openai_compat');

    // Unconfigured server defaults to None with no credential fields shown
    expect(screen.getByRole('tab', { name: 'None' })).toHaveAttribute('aria-selected', 'true');
    expect(screen.queryByLabelText('Server API key')).not.toBeInTheDocument();
    expect(screen.queryByLabelText('Basic auth username')).not.toBeInTheDocument();
    expect(screen.queryByLabelText('Auth header name')).not.toBeInTheDocument();

    // Quick-fill preset updates URL
    fireEvent.click(screen.getByRole('button', { name: 'LM Studio' }));
    expect(screen.getByLabelText('Server URL')).toHaveValue('http://localhost:1234');

    // API key mode formats Bearer token automatically for both Test and Save
    fireEvent.mouseDown(screen.getByRole('tab', { name: 'API key' }));
    fireEvent.change(screen.getByLabelText('Server API key'), {
      target: { value: 'sk-local-secret' },
    });

    fireEvent.click(screen.getByRole('button', { name: 'Test connection' }));
    await waitFor(() =>
      expect(h.probe).toHaveBeenCalledWith(
        expect.objectContaining({
          protocol: 'openai_compat',
          url: 'http://localhost:1234',
          authHeaderName: 'Authorization',
          authHeaderValue: 'Bearer sk-local-secret',
        }),
        expect.anything(),
      ),
    );

    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    await waitFor(() =>
      expect(h.llm.saveAuthHeaderValue).toHaveBeenCalledWith('llamaCpp', 'Bearer sk-local-secret'),
    );
    expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
      llamaCpp: {
        url: 'http://localhost:1234',
        model: 'qwen3-14b',
        authHeaderName: 'Authorization',
      },
    });
  });
});
