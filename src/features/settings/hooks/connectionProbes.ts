import { VaultAPI, type ApiClient } from '@/lib/api';
import type { ApiResult, TestOllamaConnectionResponse } from '@/types';

import { likelyProtocolForUrl, type ServerProtocol } from '../model/selfHostedServer';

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

/** Asks an OpenAI-compatible / llama.cpp server for its models and checks it answers a chat. */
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
 * Probes a self-hosted model server using the selected protocol, with optional
 * automatic protocol detection across OpenAI-compatible (`/v1`) and Ollama (`/api/tags`).
 */
export async function probeSelfHostedServer(
  input: SelfHostedProbeInput,
  api: ApiClient = VaultAPI,
): Promise<ApiResult<SelfHostedProbeResult>> {
  const firstProtocol = input.allowProtocolFallback
    ? likelyProtocolForUrl(input.url, input.protocol)
    : input.protocol;
  const primary = await probeProtocol(firstProtocol, input, api);
  if (primary.ok) {
    return {
      ok: true,
      data: {
        ...primary.data,
        protocol: firstProtocol,
        autoDetected: firstProtocol !== input.protocol,
      },
    };
  }

  if (input.allowProtocolFallback) {
    const fallbackProtocol: ServerProtocol =
      firstProtocol === 'openai_compat' ? 'ollama' : 'openai_compat';
    const secondary = await probeProtocol(fallbackProtocol, input, api);
    if (secondary.ok) {
      return {
        ok: true,
        data: {
          ...secondary.data,
          protocol: fallbackProtocol,
          autoDetected: fallbackProtocol !== input.protocol,
        },
      };
    }
    // If we guessed a different protocol from the URL port and both failed,
    // return the failure for the user's currently selected protocol.
    if (firstProtocol !== input.protocol) {
      return secondary;
    }
  }

  return primary;
}
