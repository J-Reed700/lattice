import { describe, expect, it, vi } from 'vitest';

import { createTestApi } from '@/tests/apiClient';

import { probeSelfHostedServer } from './connectionProbes';

describe('probeSelfHostedServer', () => {
  it('probes the selected protocol directly when fallback detection is off', async () => {
    const testLlamaCppConnection = vi.fn().mockResolvedValue({
      ok: true,
      data: { endpoint: '/v1/models', models: ['qwen-27b'] },
    });
    const testOllamaConnection = vi.fn();
    const api = createTestApi({ testLlamaCppConnection, testOllamaConnection } as never);

    const result = await probeSelfHostedServer(
      {
        protocol: 'openai_compat',
        url: 'https://gpu.example.org',
        model: '',
        authHeaderName: 'Authorization',
        authHeaderValue: '',
        allowProtocolFallback: false,
      },
      api,
    );

    expect(result).toEqual({
      ok: true,
      data: {
        endpoint: '/v1/models',
        models: ['qwen-27b'],
        protocol: 'openai_compat',
        autoDetected: false,
      },
    });
    expect(testOllamaConnection).not.toHaveBeenCalled();
  });

  it('honors the selected protocol first even when the port matches another server default', async () => {
    const testLlamaCppConnection = vi.fn().mockResolvedValue({
      ok: true,
      data: { endpoint: '/v1/models', models: ['llama3.2:latest'] },
    });
    const testOllamaConnection = vi.fn();
    const api = createTestApi({ testLlamaCppConnection, testOllamaConnection } as never);

    const result = await probeSelfHostedServer(
      {
        protocol: 'openai_compat',
        url: 'http://localhost:11434/v1',
        model: '',
        authHeaderName: '',
        authHeaderValue: '',
        allowProtocolFallback: true,
      },
      api,
    );

    expect(result).toEqual({
      ok: true,
      data: {
        endpoint: '/v1/models',
        models: ['llama3.2:latest'],
        protocol: 'openai_compat',
        autoDetected: false,
      },
    });
    expect(testLlamaCppConnection).toHaveBeenCalledOnce();
    expect(testOllamaConnection).not.toHaveBeenCalled();
  });

  it('falls back to Ollama only after OpenAI-compatible fails on an Ollama URL', async () => {
    const testLlamaCppConnection = vi.fn().mockResolvedValue({
      ok: false,
      error: 'HTTP 404 on /v1/models',
    });
    const testOllamaConnection = vi.fn().mockResolvedValue({
      ok: true,
      data: { endpoint: '/api/tags', models: ['llama3.2:latest'] },
    });
    const api = createTestApi({ testLlamaCppConnection, testOllamaConnection } as never);

    const result = await probeSelfHostedServer(
      {
        protocol: 'openai_compat',
        url: 'http://localhost:11434',
        model: '',
        authHeaderName: '',
        authHeaderValue: '',
        allowProtocolFallback: true,
      },
      api,
    );

    expect(testLlamaCppConnection).toHaveBeenCalledOnce();
    expect(testOllamaConnection).toHaveBeenCalledOnce();
    expect(result).toEqual({
      ok: true,
      data: {
        endpoint: '/api/tags',
        models: ['llama3.2:latest'],
        protocol: 'ollama',
        autoDetected: true,
      },
    });
  });

  it('falls back to the sibling protocol when the primary probe fails on a custom domain', async () => {
    const testLlamaCppConnection = vi.fn().mockResolvedValue({
      ok: false,
      error: 'HTTP 404 on /v1/models',
    });
    const testOllamaConnection = vi.fn().mockResolvedValue({
      ok: true,
      data: { endpoint: '/api/tags', models: ['qwen3:8b'] },
    });
    const api = createTestApi({ testLlamaCppConnection, testOllamaConnection } as never);

    const result = await probeSelfHostedServer(
      {
        protocol: 'openai_compat',
        url: 'https://models.internal',
        model: '',
        authHeaderName: '',
        authHeaderValue: '',
        allowProtocolFallback: true,
      },
      api,
    );

    expect(testLlamaCppConnection).toHaveBeenCalledOnce();
    expect(testOllamaConnection).toHaveBeenCalledOnce();
    expect(result).toEqual({
      ok: true,
      data: {
        endpoint: '/api/tags',
        models: ['qwen3:8b'],
        protocol: 'ollama',
        autoDetected: true,
      },
    });
  });

  it('returns the selected protocol error when both probes fail', async () => {
    const testLlamaCppConnection = vi.fn().mockResolvedValue({
      ok: false,
      error: 'connection refused on :8080',
    });
    const testOllamaConnection = vi.fn().mockResolvedValue({
      ok: false,
      error: 'connection refused on /api/tags',
    });
    const api = createTestApi({ testLlamaCppConnection, testOllamaConnection } as never);

    const result = await probeSelfHostedServer(
      {
        protocol: 'openai_compat',
        url: 'https://offline.internal',
        model: '',
        authHeaderName: '',
        authHeaderValue: '',
        allowProtocolFallback: true,
      },
      api,
    );

    expect(result).toEqual({ ok: false, error: 'connection refused on :8080' });
  });
});
