import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { VaultAPI } from '@/lib/api';
import '@/tests/interactionDom';

import { ChatTab } from './AITab/ChatTab';
import { PromptsTab } from './AITab/PromptsTab';
import { chooseRadixOption, polyfillRadixSelect } from './radixSelectTestUtils';

import type { LlmSettingsContextValue } from './AITab/useLlmSettings';

const mockLlmSettings: LlmSettingsContextValue = {
  llmSettings: {
    provider: 'auto',
    ollamaUrl: 'http://localhost:11434',
    ollamaConfigured: false,
    ollamaUtilityModel: '',
    model: '',
    ollamaAuthHeaderName: '',
    externalModelDirectories: [],
    temperature: 0.7,
    topP: 0.8,
    topK: 20,
    repeatPenalty: 1.0,
    presencePenalty: 1.5,
    answerThinking: false,
    thinkingOverride: 'auto',
    thinkingSampling: {
      temperature: 1,
      topP: 0.95,
      topK: 20,
      presencePenalty: 1.5,
      repeatPenalty: 1,
    },
    speculativeDecoding: { mode: 'off' },
    maxTokens: 131072,
    contextWindow: 131072,
    timeoutSeconds: 30,
    streamResponses: true,
    prompts: {
      systemPrompt: '',
      greetingPromptTemplate: '',
      ragPromptTemplate: '',
      noContextPromptTemplate: '',
    },
    router: {
      enabled: true,
      model: '',
      timeoutMs: 2000,
      maxTokens: 256,
      temperature: 0.1,
      ambiguityThreshold: 0.3,
      preferLastDocument: false,
      promptTemplate: '',
      clarifyPromptTemplate: '',
    },
    toolOutput: {
      excerptChars: 500,
      highlightTermsMax: 8,
      templates: {
        defaultTemplate: '',
        getDocumentTemplate: '',
        semanticSearchTemplate: '',
      },
    },
    verification: { enabled: true, temperature: 0, topP: 1, topK: 1 },
    customTools: [],
  } as never,
  isLoading: false,
  saveLlmUpdates: vi.fn().mockResolvedValue(true),
  authValueSet: { ollama: null, llamaCpp: null },
  authValueStatus: 'ready',
  saveAuthHeaderValue: vi.fn().mockResolvedValue(true),
  reload: vi.fn(),
};

vi.mock('./AITab/useLlmSettings', () => ({
  useLlmSettings: () => mockLlmSettings,
}));

describe('Connections (ChatTab)', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    polyfillRadixSelect();
    mockLlmSettings.llmSettings!.provider = 'auto';
    mockLlmSettings.llmSettings!.ollamaConfigured = false;
    mockLlmSettings.llmSettings!.model = '';
    mockLlmSettings.llmSettings!.llamaCpp = {
      url: 'http://localhost:8080',
      model: 'qwen.gguf',
      authHeaderName: '',
    };
  });

  it('renders Connections page header and unified Self-hosted server card without duplicate Active models table', () => {
    render(<ChatTab />);
    expect(screen.getByRole('heading', { level: 1, name: 'Connections' })).toBeInTheDocument();
    expect(screen.getAllByText('Default chat source').length).toBeGreaterThan(0);
    expect(screen.getByText('Self-hosted server')).toBeInTheDocument();
    expect(screen.queryByText('Active models')).not.toBeInTheDocument();
  });

  it('displays saved server model immediately on mount and lists discovered models in a dropdown on test', async () => {
    const user = userEvent.setup();
    vi.spyOn(VaultAPI, 'testLlamaCppConnection').mockResolvedValueOnce({
      ok: true,
      data: {
        endpoint: '/v1/models',
        models: ['qwen.gguf', 'qwen2.5-coder.gguf'],
      },
    });

    render(<ChatTab />);
    const modelInput = screen.getByLabelText('Model');
    expect(modelInput).toBeEnabled();
    expect(modelInput).toHaveValue('qwen.gguf');

    await user.click(screen.getByRole('button', { name: 'Test connection' }));
    expect(VaultAPI.testLlamaCppConnection).toHaveBeenCalledWith({
      url: 'http://localhost:8080',
      model: 'qwen.gguf',
      authHeaderName: '',
      authHeaderValue: '',
    });

    const modelPicker = await screen.findByRole('combobox', { name: 'Model' });
    await user.click(modelPicker);
    await user.click(screen.getByRole('option', { name: 'qwen2.5-coder.gguf' }));
    expect(modelPicker).toHaveTextContent('qwen2.5-coder.gguf');

    await user.click(screen.getByRole('button', { name: 'Save connection' }));
    expect(mockLlmSettings.saveLlmUpdates).toHaveBeenCalledWith({
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen2.5-coder.gguf',
        authHeaderName: '',
      },
    });
  });

  it('auto-detects Ollama when OpenAI-compatible fails on an Ollama URL and saves into the Ollama slot without leaving Auto', async () => {
    const user = userEvent.setup();
    vi.spyOn(VaultAPI, 'testLlamaCppConnection').mockResolvedValueOnce({
      ok: false,
      error: 'HTTP 404 on /v1/models',
    });
    vi.spyOn(VaultAPI, 'testOllamaConnection').mockResolvedValueOnce({
      ok: true,
      data: {
        endpoint: '/api/tags',
        models: ['llama3.2:latest'],
      },
    });

    render(<ChatTab />);
    const urlInput = screen.getByLabelText('Server URL');
    await user.clear(urlInput);
    await user.type(urlInput, 'http://localhost:11434');
    await user.clear(screen.getByLabelText('Model'));

    await user.click(screen.getByRole('button', { name: 'Test connection' }));
    expect(VaultAPI.testLlamaCppConnection).toHaveBeenCalled();
    expect(VaultAPI.testOllamaConnection).toHaveBeenCalled();
    await waitFor(() =>
      expect(screen.getByRole('combobox', { name: 'Model' })).toHaveTextContent('llama3.2:latest'),
    );

    await user.click(screen.getByRole('button', { name: 'Save connection' }));
    expect(mockLlmSettings.saveLlmUpdates).toHaveBeenCalledWith({
      ollamaConfigured: true,
      ollamaUrl: 'http://localhost:11434',
      model: 'llama3.2:latest',
      ollamaUtilityModel: '',
      ollamaAuthHeaderName: '',
    });
  });

  it('unifies Self-hosted server in Default chat source and aligns provider with the active protocol', async () => {
    const user = userEvent.setup();
    render(<ChatTab />);

    await chooseRadixOption(screen.getByLabelText('Default chat source'), 'Self-hosted server', user);
    expect(mockLlmSettings.saveLlmUpdates).toHaveBeenCalledWith({ provider: 'llamacpp' });
  });

  it('tests and saves custom authentication headers and prevents partial header pairs', async () => {
    mockLlmSettings.llmSettings!.provider = 'llamacpp';
    vi.spyOn(VaultAPI, 'testLlamaCppConnection').mockResolvedValueOnce({
      ok: true,
      data: { endpoint: '/v1/chat/completions', models: ['qwen.gguf'] },
    });
    const user = userEvent.setup();
    render(<ChatTab />);

    const url = screen.getByLabelText('Server URL');
    await user.clear(url);
    await user.type(url, 'https://llama.example.com');

    await user.click(screen.getByRole('tab', { name: 'Custom header' }));
    await user.type(screen.getByLabelText('Auth header name'), 'Authorization');

    // Partial header pair is rejected
    await user.click(screen.getByRole('button', { name: 'Save connection' }));
    expect(mockLlmSettings.saveLlmUpdates).not.toHaveBeenCalled();

    await user.type(screen.getByLabelText('Auth header value'), 'Basic test-token');
    await user.click(screen.getByRole('button', { name: 'Test connection' }));
    expect(VaultAPI.testLlamaCppConnection).toHaveBeenCalledWith({
      url: 'https://llama.example.com',
      model: 'qwen.gguf',
      authHeaderName: 'Authorization',
      authHeaderValue: 'Basic test-token',
    });

    await user.click(screen.getByRole('button', { name: 'Save connection' }));
    expect(mockLlmSettings.saveAuthHeaderValue).toHaveBeenCalledWith('llamaCpp', 'Basic test-token');
    expect(mockLlmSettings.saveLlmUpdates).toHaveBeenCalledWith({
      llamaCpp: {
        url: 'https://llama.example.com',
        model: 'qwen.gguf',
        authHeaderName: 'Authorization',
      },
    });
  });
});

describe('PromptsTab verification', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockLlmSettings.llmSettings!.verification = {
      enabled: true,
      temperature: 0,
      topP: 1,
      topK: 1,
    };
  });

  it('shows the judge sampling knobs under the toggle, greedy by default', () => {
    render(<PromptsTab />);

    expect(screen.getByLabelText('Verify responses')).toBeInTheDocument();
    expect(screen.getByLabelText('Verification temperature')).toHaveValue('0');
    expect(screen.getByLabelText('Verification top P')).toHaveValue('1');
    expect(screen.getByLabelText('Verification top K')).toHaveValue('1');
    expect(screen.queryByLabelText('Max tokens')).not.toBeInTheDocument();
  });

  it('explains why a verdict is deterministic', () => {
    render(<PromptsTab />);
    expect(screen.getByText(/Keep temperature at 0 for consistent checks/)).toBeInTheDocument();
  });

  it('disables the knobs when verification is off, because they do nothing then', () => {
    mockLlmSettings.llmSettings!.verification = {
      enabled: false,
      temperature: 0,
      topP: 1,
      topK: 1,
    };
    render(<PromptsTab />);

    expect(screen.getByLabelText('Verification temperature')).toBeDisabled();
    expect(screen.getByLabelText('Verification top P')).toBeDisabled();
    expect(screen.getByLabelText('Verification top K')).toBeDisabled();
  });

  it('persists a changed temperature without dropping the other verification fields', async () => {
    render(<PromptsTab />);

    const temperature = screen.getByLabelText('Verification temperature');
    fireEvent.change(temperature, { target: { value: '0.5' } });
    fireEvent.blur(temperature);

    await waitFor(() => {
      expect(mockLlmSettings.saveLlmUpdates).toHaveBeenCalledWith({
        verification: { enabled: true, temperature: 0.5, topP: 1, topK: 1 },
      });
    });
  });

  it('saves a large value as typed', async () => {
    render(<PromptsTab />);

    const topK = screen.getByLabelText('Verification top K');
    fireEvent.change(topK, { target: { value: '9999' } });
    fireEvent.blur(topK);

    await waitFor(() => {
      expect(mockLlmSettings.saveLlmUpdates).toHaveBeenCalledWith({
        verification: { enabled: true, temperature: 0, topP: 1, topK: 9999 },
      });
    });
  });
});
