import { describe, expect, it } from 'vitest';

import { makeAppSettings } from '@/tests/fixtures/appSettings';

import {
  buildServerSaveUpdates,
  DEFAULT_OLLAMA_URL,
  DEFAULT_OPENAI_COMPAT_URL,
  encodeBasicAuthHeader,
  formatBearerAuthHeader,
  isOllamaConnectionSaved,
  isOllamaModelSharedWithCloud,
  isOpenAiCompatConnectionSaved,
  isServerDraftDirty,
  preferredServerProtocol,
  providerUpdatesForChatSource,
  readServerDraft,
  savedServerAuth,
  serverAuthHeader,
  serverAuthProblem,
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
        { ollama: 'bearer', llamaCpp: null },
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

  it('builds minimal save updates without hijacking a configured self-hosted server or overwriting a cloud model', () => {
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

    // Fresh Self-hosted setup (active ollama slot has no saved details yet): saving OpenAI-compatible aligns provider
    expect(
      buildServerSaveUpdates(
        { ...base, provider: 'ollama', ollamaConfigured: false, ollamaUrl: DEFAULT_OLLAMA_URL },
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

    // Already-configured self-hosted server: saving the sibling protocol does NOT hijack provider
    expect(
      buildServerSaveUpdates(
        { ...base, provider: 'ollama', ollamaConfigured: true, ollamaUrl: 'http://nas:11434' },
        {
          protocol: 'openai_compat',
          url: 'https://vllm.example.org',
          model: 'qwen.gguf',
          utilityModel: '',
          authHeaderName: '',
        },
      ),
    ).toEqual({
      llamaCpp: {
        url: 'https://vllm.example.org',
        model: 'qwen.gguf',
        authHeaderName: '',
      },
    });

    // Explicit activateForChat switches provider
    expect(
      buildServerSaveUpdates(
        { ...base, provider: 'ollama', ollamaConfigured: true, ollamaUrl: 'http://nas:11434' },
        {
          protocol: 'openai_compat',
          url: 'https://vllm.example.org',
          model: 'qwen.gguf',
          utilityModel: '',
          authHeaderName: '',
        },
        { activateForChat: true },
      ),
    ).toEqual({
      provider: 'llamacpp',
      llamaCpp: {
        url: 'https://vllm.example.org',
        model: 'qwen.gguf',
        authHeaderName: '',
      },
    });

    // Active cloud provider: saving Ollama NEVER overwrites `llm.model`
    const cloudPatch = buildServerSaveUpdates(
      { ...base, provider: 'openai', model: 'gpt-4o', ollamaConfigured: true },
      {
        protocol: 'ollama',
        url: 'http://nas.local:11434',
        model: 'qwen3:8b',
        utilityModel: 'qwen3:1.7b',
        authHeaderName: '',
      },
    );
    expect(isOllamaModelSharedWithCloud({ ...base, provider: 'openai', model: 'gpt-4o' })).toBe(
      true,
    );
    expect(cloudPatch).toEqual({
      ollamaConfigured: true,
      ollamaUrl: 'http://nas.local:11434',
      ollamaUtilityModel: 'qwen3:1.7b',
      ollamaAuthHeaderName: '',
    });
    expect('model' in cloudPatch).toBe(false);
  });

  it('tracks dirty drafts accurately and encodes UTF-8 Basic Auth', () => {
    const saved = {
      protocol: 'openai_compat' as const,
      url: 'http://localhost:8080',
      model: 'qwen',
      utilityModel: '',
      authHeaderName: '',
    };
    expect(isServerDraftDirty(saved, { ...saved }, '')).toBe(false);
    expect(isServerDraftDirty(saved, { ...saved, url: 'http://localhost:9090' }, '')).toBe(true);
    expect(isServerDraftDirty(saved, { ...saved }, 'Bearer tok')).toBe(true);
    expect(encodeBasicAuthHeader('ada', 'lovelace')).toBe(`Basic ${btoa('ada:lovelace')}`);
  });

  it('shows a saved header by its name and the scheme of its stored value', () => {
    expect(savedServerAuth('', null)).toEqual({ mode: 'none' });
    expect(savedServerAuth('Authorization', 'bearer')).toEqual({ mode: 'api_key', key: '' });
    expect(savedServerAuth('authorization', 'basic')).toEqual({
      mode: 'basic',
      username: '',
      password: '',
    });
    // Nothing stored yet (or Keychain unanswered): an Authorization header reads as an API key.
    expect(savedServerAuth('Authorization', null)).toEqual({ mode: 'api_key', key: '' });
    expect(savedServerAuth('Authorization', 'other')).toEqual({
      mode: 'custom_header',
      name: 'Authorization',
      value: '',
    });
    expect(savedServerAuth(' X-API-Key ', 'other')).toEqual({
      mode: 'custom_header',
      name: 'X-API-Key',
      value: '',
    });
    expect(savedServerAuth('', 'other')).toEqual({ mode: 'custom_header', name: '', value: '' });
  });

  it('builds the header each method sends', () => {
    expect(serverAuthHeader({ mode: 'none' })).toEqual({ name: '', value: '' });
    expect(serverAuthHeader({ mode: 'api_key', key: ' sk-1 ' })).toEqual({
      name: 'Authorization',
      value: 'Bearer sk-1',
    });
    expect(serverAuthHeader({ mode: 'api_key', key: 'Bearer' })).toEqual({
      name: 'Authorization',
      value: '',
    });
    expect(serverAuthHeader({ mode: 'basic', username: 'ada', password: 'lovelace' })).toEqual({
      name: 'Authorization',
      value: `Basic ${btoa('ada:lovelace')}`,
    });
    expect(serverAuthHeader({ mode: 'basic', username: ' ', password: 'lovelace' })).toEqual({
      name: 'Authorization',
      value: '',
    });
    expect(serverAuthHeader({ mode: 'custom_header', name: ' X-Key ', value: ' v ' })).toEqual({
      name: 'X-Key',
      value: 'v',
    });
  });

  it('lets a stored value stand in for an empty input only under the saved method', () => {
    expect(serverAuthProblem({ mode: 'none' }, false)).toBeNull();
    expect(serverAuthProblem({ mode: 'api_key', key: '' }, true)).toBeNull();
    expect(serverAuthProblem({ mode: 'api_key', key: '' }, false)).toBe(
      'Enter an API key, or choose None.',
    );
    expect(serverAuthProblem({ mode: 'basic', username: '', password: 'pw' }, true)).toBe(
      'Enter a username for Basic auth.',
    );
    expect(serverAuthProblem({ mode: 'basic', username: '', password: '' }, false)).toBe(
      'Enter a username and password, or choose None.',
    );
    expect(serverAuthProblem({ mode: 'basic', username: 'ada', password: '' }, false)).toBeNull();
    expect(serverAuthProblem({ mode: 'custom_header', name: '', value: 'v' }, false)).toBe(
      'Enter the header name.',
    );
    expect(serverAuthProblem({ mode: 'custom_header', name: 'X-Key', value: '' }, false)).toBe(
      'Enter the header value.',
    );
    expect(serverAuthProblem({ mode: 'custom_header', name: 'X-Key', value: '' }, true)).toBeNull();
    expect(serverAuthProblem({ mode: 'custom_header', name: '', value: '' }, false)).toBeNull();
  });

  it('formats Bearer tokens without double-prefixing Bearer', () => {
    expect(formatBearerAuthHeader('')).toBe('');
    expect(formatBearerAuthHeader('   ')).toBe('');
    expect(formatBearerAuthHeader('sk-test-123')).toBe('Bearer sk-test-123');
    expect(formatBearerAuthHeader('Bearer sk-test-123')).toBe('Bearer sk-test-123');
    expect(formatBearerAuthHeader('bearer   sk-test-123 ')).toBe('Bearer sk-test-123');
    expect(formatBearerAuthHeader('Bearer   ')).toBe('');
  });
});
