import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { deferred } from '@/tests/deferred';
import { render } from '@/tests/renderWithQueryClient';

import { ChatTab } from './ChatTab';
import { chooseRadixOption } from '../radixSelectTestUtils';

const h = vi.hoisted(() => ({
  llm: {
    llmSettings: null as null | Record<string, any>,
    isLoading: false,
    authValueSet: { ollama: false, llamaCpp: false },
    authValueStatus: 'ready' as 'loading' | 'error' | 'ready',
    saveLlmUpdates: vi.fn(),
    saveAuthHeaderValue: vi.fn(),
    reload: vi.fn(),
  },
  probe: vi.fn(),
  setCloudApiKey: vi.fn(),
  toast: { success: vi.fn(), error: vi.fn() },
}));

vi.mock('./useLlmSettings', () => ({ useLlmSettings: () => h.llm }));
vi.mock('@/features/settings/hooks/connectionProbes', () => ({
  probeSelfHostedServer: (...args: unknown[]) => h.probe(...args),
}));
vi.mock('@/features/settings/hooks/useSettingsQuery', () => ({
  useCloudApiKeyMutation: () => ({ setCloudApiKey: h.setCloudApiKey }),
}));
vi.mock('@/stores/toastStore', () => ({ toast: h.toast }));

const settings = (overrides: Record<string, unknown> = {}) => ({
  provider: 'ollama',
  ollamaConfigured: true,
  ollamaUrl: 'http://garden.local:11434',
  model: 'mistral',
  ollamaUtilityModel: '',
  ollamaAuthHeaderName: '',
  boundedConversationMemory: true,
  llamaCpp: { url: 'http://localhost:8080', model: '', authHeaderName: '' },
  router: { model: 'tiny-router' },
  ...overrides,
});

describe('ChatTab (Connections)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    h.llm.isLoading = false;
    h.llm.authValueSet = { ollama: false, llamaCpp: false };
    h.llm.authValueStatus = 'ready';
    h.llm.llmSettings = settings();
    h.llm.saveLlmUpdates.mockResolvedValue(true);
    h.llm.saveAuthHeaderValue.mockResolvedValue(true);
  });

  it('shows loading, then a retry when settings cannot be read', () => {
    h.llm.isLoading = true;
    h.llm.llmSettings = null;
    const first = render(<ChatTab />);
    expect(screen.getByText('Loading…')).toBeInTheDocument();
    first.unmount();
    h.llm.isLoading = false;
    render(<ChatTab />);
    expect(screen.getByText("Couldn't read connection settings.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(h.llm.reload).toHaveBeenCalled();
    expect(screen.queryByText('Self-hosted server')).not.toBeInTheDocument();
  });

  describe('default chat source', () => {
    it.each([
      ['OpenAI', { provider: 'openai', model: '' }],
      ['Anthropic', { provider: 'anthropic', model: '' }],
      ['Google', { provider: 'google', model: '' }],
      ['On this computer only', { provider: 'local' }],
    ])('switching to %s saves its defaults', async (label, update) => {
      render(<ChatTab />);
      await chooseRadixOption(screen.getByLabelText('Default chat source'), label);
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith(update);
    });

    it('keeps self-hosted server visible when local is selected if a remote role or server is saved', () => {
      h.llm.llmSettings = settings({
        provider: 'local',
        ollamaConfigured: false,
        ollamaUrl: 'http://localhost:11434',
        llamaCpp: { url: 'http://localhost:8080', model: '', authHeaderName: '' },
      });
      const first = render(<ChatTab />);
      expect(screen.queryByText('Self-hosted server')).not.toBeInTheDocument();
      first.unmount();

      h.llm.llmSettings = settings({
        provider: 'local',
        ollamaConfigured: false,
        ollamaUrl: 'http://localhost:11434',
        llamaCpp: { url: '', model: '', authHeaderName: '' },
        learningModel: { kind: 'llama_cpp', model: 'gemma-27b' },
      });
      render(<ChatTab />);
      expect(screen.getByText('Self-hosted server')).toBeInTheDocument();
    });

    it('jumps to Models & Roles from the header action', () => {
      const listener = vi.fn();
      window.addEventListener('settings:navigate-tab', listener);
      try {
        render(<ChatTab />);
        fireEvent.click(screen.getByRole('button', { name: 'Models & Roles' }));
        expect((listener.mock.calls[0][0] as CustomEvent).detail).toEqual({
          tab: 'downloaded-models',
        });
      } finally {
        window.removeEventListener('settings:navigate-tab', listener);
      }
    });
  });

  describe('cloud connection', () => {
    beforeEach(() => {
      h.llm.llmSettings = settings({
        provider: 'anthropic',
        ollamaConfigured: false,
        ollamaUrl: 'http://localhost:11434',
        model: 'claude-opus-5',
      });
    });

    it('saves a changed model name on blur, never a blank one', () => {
      render(<ChatTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Enter a model ID manually' }));
      const model = screen.getByLabelText('Model');
      fireEvent.change(model, { target: { value: '  claude-sonnet-5 ' } });
      fireEvent.blur(model);
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({ model: 'claude-sonnet-5' });
      fireEvent.change(model, { target: { value: '  ' } });
      fireEvent.blur(model);
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledTimes(1);
    });

    it('stores the API key in the keychain and clears the field', async () => {
      const pending = deferred<{ ok: true }>();
      h.setCloudApiKey.mockReturnValueOnce(pending.promise);
      render(<ChatTab />);
      expect(screen.getByRole('button', { name: 'Save key' })).toBeDisabled();
      fireEvent.change(screen.getByLabelText('API key'), { target: { value: ' sk-test ' } });
      fireEvent.click(screen.getByRole('button', { name: 'Save key' }));
      expect(screen.getByRole('button', { name: 'Saving…' })).toBeDisabled();
      expect(h.setCloudApiKey).toHaveBeenCalledWith({ provider: 'anthropic', key: 'sk-test' });
      await act(async () => {
        pending.resolve({ ok: true });
        await pending.promise;
      });
      expect(h.toast.success).toHaveBeenCalledWith('API key saved');
      expect(screen.getByLabelText('API key')).toHaveValue('');
    });

    it('reports a key the keychain refused', async () => {
      h.setCloudApiKey.mockResolvedValueOnce({ ok: false, error: 'keychain locked' });
      render(<ChatTab />);
      fireEvent.change(screen.getByLabelText('API key'), { target: { value: 'sk-test' } });
      fireEvent.click(screen.getByRole('button', { name: 'Save key' }));
      await waitFor(() =>
        expect(h.toast.error).toHaveBeenCalledWith('Could not save API key', {
          message: 'keychain locked',
        }),
      );
      expect(screen.getByLabelText('API key')).toHaveValue('sk-test');
    });
  });

  describe('unified self-hosted server', () => {
    it('shows the saved Ollama model immediately without requiring a connection test first', () => {
      render(<ChatTab />);
      expect(screen.getByLabelText('Model')).toBeEnabled();
      expect(screen.getByLabelText('Model')).toHaveValue('mistral');
    });

    it('needs a URL before testing', () => {
      render(<ChatTab />);
      fireEvent.change(screen.getByLabelText('Server URL'), { target: { value: '  ' } });
      fireEvent.click(screen.getByRole('button', { name: 'Test connection' }));
      expect(h.toast.error).toHaveBeenCalledWith('Enter a server URL first');
      expect(h.probe).not.toHaveBeenCalled();
    });

    it('discovers models on Test connection, preserves them while editing, and saves the whole connection', async () => {
      h.probe.mockResolvedValueOnce({
        ok: true,
        data: {
          models: ['mistral', 'phi'],
          endpoint: 'http://garden.local:11434/api/tags',
          protocol: 'ollama',
          autoDetected: false,
        },
      });
      render(<ChatTab />);
      fireEvent.click(screen.getByRole('button', { name: 'Test connection' }));
      await waitFor(() =>
        expect(h.toast.success).toHaveBeenCalledWith('Connected — 2 models available'),
      );
      expect(
        screen.getByText('2 models from http://garden.local:11434/api/tags'),
      ).toBeInTheDocument();
      expect(screen.getByRole('group', { name: 'Models reported by server' })).toBeInTheDocument();

      fireEvent.click(screen.getByRole('button', { name: 'phi' }));
      expect(screen.getByLabelText('Model')).toHaveValue('phi');
      fireEvent.change(screen.getByLabelText('Utility model'), { target: { value: 'phi-mini' } });

      fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
      await waitFor(() =>
        expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
          ollamaConfigured: true,
          ollamaUrl: 'http://garden.local:11434',
          model: 'phi',
          ollamaUtilityModel: 'phi-mini',
          ollamaAuthHeaderName: '',
        }),
      );
      expect(h.toast.success).toHaveBeenCalledWith('Server connection saved');
    });

    it('switches between OpenAI-compatible and Ollama tabs without mutating provider until Use for chat is clicked', async () => {
      const user = userEvent.setup();
      h.llm.llmSettings = settings({
        provider: 'ollama',
        llamaCpp: {
          url: 'https://vllm.example.org',
          model: 'Qwen/Qwen3-32B',
          authHeaderName: '',
        },
      });
      render(<ChatTab />);

      await user.click(screen.getByRole('tab', { name: 'OpenAI-compatible' }));
      expect(h.llm.saveLlmUpdates).not.toHaveBeenCalled();
      expect(screen.getByLabelText('Server URL')).toHaveValue('https://vllm.example.org');
      expect(screen.getByLabelText('Model')).toHaveValue('Qwen/Qwen3-32B');

      await user.click(screen.getByRole('button', { name: 'Use for chat' }));
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({ provider: 'llamacpp' });
    });

    it('never mutates persisted settings during Test connection and preserves active provider on Save connection', async () => {
      h.llm.llmSettings = settings({
        provider: 'llamacpp',
        ollamaConfigured: false,
        model: '',
        llamaCpp: { url: 'http://localhost:8080', model: 'qwen.gguf', authHeaderName: '' },
      });
      h.probe.mockResolvedValueOnce({
        ok: true,
        data: {
          models: ['qwen3:8b'],
          endpoint: '/api/tags',
          protocol: 'ollama',
          autoDetected: true,
        },
      });
      render(<ChatTab />);
      fireEvent.change(screen.getByLabelText('Server URL'), {
        target: { value: 'http://localhost:11434' },
      });
      fireEvent.change(screen.getByLabelText('Model'), { target: { value: '' } });
      fireEvent.click(screen.getByRole('button', { name: 'Test connection' }));
      await waitFor(() =>
        expect(h.toast.success).toHaveBeenCalledWith(
          'Connected — detected Ollama server (1 model)',
        ),
      );
      expect(h.llm.saveLlmUpdates).not.toHaveBeenCalled();
      expect(screen.getByLabelText('Model')).toHaveValue('qwen3:8b');

      fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
      await waitFor(() =>
        expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
          ollamaConfigured: true,
          ollamaUrl: 'http://localhost:11434',
          model: 'qwen3:8b',
          ollamaUtilityModel: '',
          ollamaAuthHeaderName: '',
        }),
      );
    });

    it('reports an unreachable server with its detailed reason', async () => {
      render(<ChatTab />);
      h.probe.mockResolvedValueOnce({
        ok: false,
        error: 'connect failed',
        details: { details: 'connection refused on 11434' },
      });
      fireEvent.click(screen.getByRole('button', { name: 'Test connection' }));
      await waitFor(() =>
        expect(h.toast.error).toHaveBeenCalledWith("Couldn't reach the model server", {
          message: 'connection refused on 11434',
        }),
      );
    });
  });

  describe('unified authentication', () => {
    it('auto-expands when a header is saved, builds Basic Auth, and handles Keychain half-configured recovery', async () => {
      h.llm.llmSettings = settings({ ollamaAuthHeaderName: 'Authorization' });
      h.llm.authValueSet = { ollama: false, llamaCpp: false };
      render(<ChatTab />);

      expect(
        screen.getByText(
          'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.',
        ),
      ).toBeInTheDocument();

      // Switch to Basic auth mode and build Basic Auth header
      fireEvent.mouseDown(screen.getByRole('tab', { name: 'Basic auth' }));
      fireEvent.click(screen.getByRole('button', { name: 'Set header' }));
      expect(h.toast.error).toHaveBeenCalledWith('Enter a username for basic auth');
      fireEvent.change(screen.getByLabelText('Basic auth username'), { target: { value: 'ada' } });
      fireEvent.change(screen.getByLabelText('Basic auth password'), {
        target: { value: 'lovelace' },
      });
      fireEvent.click(screen.getByRole('button', { name: 'Set header' }));
      await waitFor(() =>
        expect(h.llm.saveAuthHeaderValue).toHaveBeenCalledWith(
          'ollama',
          `Basic ${btoa('ada:lovelace')}`,
        ),
      );
      expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({ ollamaAuthHeaderName: 'Authorization' });

      // Clear header
      fireEvent.click(screen.getByRole('button', { name: 'Clear header' }));
      await waitFor(() =>
        expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({ ollamaAuthHeaderName: '' }),
      );
      expect(h.llm.saveAuthHeaderValue).toHaveBeenCalledWith('ollama', null);
    });

    it('hides broken-header warning and Clear header while Keychain status is loading or errored', async () => {
      h.llm.llmSettings = settings({ ollamaAuthHeaderName: 'Authorization' });
      h.llm.authValueSet = { ollama: false, llamaCpp: false };
      h.llm.authValueStatus = 'loading';
      const { rerender } = render(<ChatTab />);
      expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
      expect(
        screen.getByText('Checking Keychain for the saved header value…'),
      ).toBeInTheDocument();

      h.llm.authValueStatus = 'error';
      rerender(<ChatTab />);
      expect(screen.queryByRole('button', { name: 'Clear header' })).not.toBeInTheDocument();
      expect(
        screen.getByText('Couldn’t check Keychain status. Saved header settings are preserved.'),
      ).toBeInTheDocument();

      fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
      await waitFor(() =>
        expect(h.llm.saveLlmUpdates).toHaveBeenCalledWith({
          ollamaConfigured: true,
          ollamaUrl: 'http://garden.local:11434',
          model: 'mistral',
          ollamaUtilityModel: '',
          ollamaAuthHeaderName: 'Authorization',
        }),
      );
    });
  });
});
