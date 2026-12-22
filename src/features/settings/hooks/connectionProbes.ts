import { VaultAPI, type ApiClient } from '@/lib/api';
import type { ApiResult, TestOllamaConnectionResponse } from '@/types';

import type { ServerProtocol } from '../model/selfHostedServer';

export interface SelfHostedProbeInput {
  protocol: ServerProtocol;
  url: string;
  model: string;
  authHeaderName: string;
  authHeaderValue: string;
  /**
   * When true, if the selected protocol fails to respond and the URL can be
   * probed without relying on a protocol-bound stored Keychain header, try the
   * sibling protocol so pasting an Ollama URL on OpenAI-compatible (or vice
   * versa) auto-detects cleanly.
   */
  allowProtocolFallback?: boolean;
}

export interface SelfHostedProbeResult extends TestOllamaConnectionResponse {
  protocol: ServerProtocol;
  autoDetected: boolean;
}

/** Asks an OpenAI-compatible / llama.cpp server for its model list (`/v1/models`) without loading a model. */
export const probeLlamaCppServer = (
  connection: Parameters<typeof VaultAPI.testLlamaCppConnection>[0],
  api: ApiClient = VaultAPI,
) => api.testLlamaCppConnection(connection);

/** Sends one test query to a custom search tool. Changes nothing. */
export const probeCustomTool = (
  request: Parameters<typeof VaultAPI.testCustomTool>[0],
  api: ApiClient = VaultAPI,
) => api.testCustomTool(request);

/** Asks an Ollama server for its models through the native API. Changes nothing. */
export const probeOllamaServer = (
  request: Parameters<typeof VaultAPI.testOllamaConnection>[0],
  api: ApiClient = VaultAPI,
) => api.testOllamaConnection(request);

async function probeProtocol(
  protocol: ServerProtocol,
  input: SelfHostedProbeInput,
  api: ApiClient,
): Promise<ApiResult<TestOllamaConnectionResponse>> {
  if (protocol === 'openai_compat') {
    return probeLlamaCppServer(
      {
        url: input.url,
        model: input.model,
        authHeaderName: input.authHeaderName,
        authHeaderValue: input.authHeaderValue,
      },
      api,
    );
  }
  return probeOllamaServer(
    {
      ollamaUrl: input.url,
      authHeaderName: input.authHeaderName,
      authHeaderValue: input.authHeaderValue,
    },
    api,
  );
}

/**
 * Probes a self-hosted model server using the user's selected protocol first.
 * Only when that probe fails and `allowProtocolFallback` is enabled does it
 * try the sibling protocol so a pasted Ollama URL on OpenAI-compatible (or
 * vice versa) can recover without ever overriding a working chosen protocol.
 */
export async function probeSelfHostedServer(
  input: SelfHostedProbeInput,
  api: ApiClient = VaultAPI,
): Promise<ApiResult<SelfHostedProbeResult>> {
  const primary = await probeProtocol(input.protocol, input, api);
  if (primary.ok) {
    return {
      ok: true,
      data: {
        ...primary.data,
        protocol: input.protocol,
        autoDetected: false,
      },
    };
  }

  if (input.allowProtocolFallback) {
    const fallbackProtocol: ServerProtocol =
      input.protocol === 'openai_compat' ? 'ollama' : 'openai_compat';
    const secondary = await probeProtocol(fallbackProtocol, input, api);
    if (secondary.ok) {
      return {
        ok: true,
        data: {
          ...secondary.data,
          protocol: fallbackProtocol,
          autoDetected: true,
        },
      };
    }
  }

  return primary;
}
