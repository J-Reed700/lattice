import { describe, expect, it } from 'vitest';

import { makeAppSettings } from '@/tests/fixtures/appSettings';

import {
  buildServerSaveUpdates,
  DEFAULT_OLLAMA_URL,
  DEFAULT_OPENAI_COMPAT_URL,
  encodeBasicAuthHeader,
  isOllamaConnectionSaved,
  isOpenAiCompatConnectionSaved,
  likelyProtocolForUrl,
  preferredServerProtocol,
  providerUpdatesForChatSource,
  readServerDraft,
  shouldShowSelfHostedServer,
  toDefaultChatSource,
} from './selfHostedServer';

describe('selfHostedServer domain adapter', () => {
  it('maps persisted providers into unified DefaultChatSource choices', () => {
    expect(toDefaultChatSource(undefined)).toBe('auto');
    expect(toDefaultChatSource('auto')).toBe('auto');
    expect(toDefaultChatSource('local')).toBe('local');
    expect(toDefaultChatSource('llamacpp')).toBe('self_hosted');
    expect(toDefaultChatSource('ollama')).toBe('self_hosted');
    expect(toDefaultChatSource('openai')).toBe('openai');
    expect(toDefaultChatSource('anthropic')).toBe('anthropic');
    expect(toDefaultChatSource('google')).toBe('google');
  });

  it('maps DefaultChatSource selections back into persisted provider patches', () => {
    expect(providerUpdatesForChatSource('auto', 'openai_compat')).toEqual({ provider: 'auto' });
    expect(providerUpdatesForChatSource('local', 'ollama')).toEqual({ provider: 'local' });
    expect(providerUpdatesForChatSource('self_hosted', 'openai_compat')).toEqual({
      provider: 'llamacpp',
    });
    expect(providerUpdatesForChatSource('self_hosted', 'ollama')).toEqual({
      provider: 'ollama',
    });
    expect(providerUpdatesForChatSource('anthropic', 'openai_compat')).toEqual({
      provider: 'anthropic',
      model: '',
    });
  });

  it('detects saved OpenAI-compatible and Ollama slots accurately', () => {
    const untouched = makeAppSettings().llm;
    expect(isOpenAiCompatConnectionSaved(untouched)).toBe(false);
    expect(isOllamaConnectionSaved(untouched)).toBe(false);

    expect(
      isOpenAiCompatConnectionSaved({
        ...untouched,
        llamaCpp: { url: DEFAULT_OPENAI_COMPAT_URL, model: 'qwen3-8b', authHeaderName: '' },
      }),
    ).toBe(true);

    expect(
      isOllamaConnectionSaved({
        ...untouched,
        ollamaConfigured: true,
        ollamaUrl: DEFAULT_OLLAMA_URL,
      }),
    ).toBe(true);
  });

  it('picks the preferred initial protocol from active provider or saved connections', () => {
    const base = makeAppSettings().llm;
    expect(preferredServerProtocol(null)).toBe('openai_compat');
    expect(preferredServerProtocol({ ...base, provider: 'ollama' })).toBe('ollama');
    expect(preferredServerProtocol({ ...base, provider: 'llamacpp' })).toBe('openai_compat');
    expect(
      preferredServerProtocol({
        ...base,
        provider: 'auto',
        ollamaConfigured: true,
      }),
    ).toBe('ollama');
    expect(
      preferredServerProtocol(
        { ...base, provider: 'auto' },
        { ollama: true, llamaCpp: false },
      ),
    ).toBe('ollama');
  });

  it('reads drafts without leaking active cloud model names into Ollama', () => {
    const base = makeAppSettings().llm;
    const cloudActive = { ...base, provider: 'openai' as const, model: 'gpt-5' };
    expect(readServerDraft(cloudActive, 'ollama').model).toBe('');

    const ollamaSaved = {
      ...base,
      provider: 'auto' as const,
      ollamaConfigured: true,
      ollamaUrl: 'http://nas.local:11434',
      model: 'qwen3:14b',
      ollamaUtilityModel: 'qwen3:1.7b',
      ollamaAuthHeaderName: 'Authorization',
    };
    expect(readServerDraft(ollamaSaved, 'ollama')).toEqual({
      protocol: 'ollama',
      url: 'http://nas.local:11434',
      model: 'qwen3:14b',
      utilityModel: 'qwen3:1.7b',
      authHeaderName: 'Authorization',
    });
  });

  it('shows self-hosted server section for auto, self_hosted, or any configured remote slot', () => {
    const base = makeAppSettings().llm;
    expect(shouldShowSelfHostedServer({ ...base, provider: 'auto' })).toBe(true);
    expect(shouldShowSelfHostedServer({ ...base, provider: 'llamacpp' })).toBe(true);
    expect(shouldShowSelfHostedServer({ ...base, provider: 'local' })).toBe(false);
    expect(
      shouldShowSelfHostedServer({
        ...base,
        provider: 'local',
        learningModel: { kind: 'llama_cpp', model: 'qwen-32b' },
      }),
    ).toBe(true);
  });

  it('builds minimal save updates and aligns self-hosted provider when protocol switches', () => {
    const base = makeAppSettings().llm;

    // Under Auto, saving OpenAI-compatible updates llamaCpp without switching out of Auto
    expect(
      buildServerSaveUpdates(base, {
        protocol: 'openai_compat',
        url: ' https://gpu.example.org ',
        model: ' qwen3-32b ',
        utilityModel: '',
        authHeaderName: ' Authorization ',
      }),
    ).toEqual({
      llamaCpp: {
        url: 'https://gpu.example.org',
        model: 'qwen3-32b',
        authHeaderName: 'Authorization',
      },
    });

    // When provider is 'ollama' (Self-hosted server) and user switches protocol to OpenAI-compatible
    expect(
      buildServerSaveUpdates(
        { ...base, provider: 'ollama' },
        {
          protocol: 'openai_compat',
          url: 'http://localhost:8080',
          model: 'qwen.gguf',
          utilityModel: 'qwen-small.gguf',
          authHeaderName: '',
        },
      ),
    ).toEqual({
      provider: 'llamacpp',
      llamaCpp: {
        url: 'http://localhost:8080',
        model: 'qwen.gguf',
        authHeaderName: '',
      },
      utilityModel: { kind: 'llama_cpp', model: 'qwen-small.gguf' },
    });
  });

  it('infers likely protocol from port or /v1 path and encodes UTF-8 Basic Auth', () => {
    expect(likelyProtocolForUrl('http://localhost:11434', 'openai_compat')).toBe('ollama');
    expect(likelyProtocolForUrl('http://localhost:8000/v1', 'ollama')).toBe('openai_compat');
    expect(likelyProtocolForUrl('https://llm.internal', 'ollama')).toBe('ollama');
    expect(encodeBasicAuthHeader('ada', 'lovelace')).toBe(`Basic ${btoa('ada:lovelace')}`);
  });
});
