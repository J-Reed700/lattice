/**
 * Pure domain adapter for unified self-hosted model server connections.
 *
 * Lattice supports two wire protocols for user-hosted model servers:
 * - `openai_compat`: OpenAI-compatible `/v1` (`llama.cpp` / `llama-server`,
 *   `vLLM`, `LM Studio`, `mlx_lm`, `LiteLLM`, etc.), stored under `llm.llamaCpp`.
 * - `ollama`: Ollama native `/api/*` (`/api/tags`, `/api/show`, `/api/chat`
 *   with `num_ctx` clamping), stored under `llm.ollama*`.
 *
 * This module maps both persisted slices into a single orthogonal UI model so
 * users configure one "Self-hosted server" experience without losing backwards
 * compatibility when either (or both) backend slots are saved.
 */

import type { RemoteAuthStatusDto, RemoteServer } from '@/lib/bindings';
import type { LLMSettings } from '@/types/api/settings';
import { isCloudProvider } from '@/utils/chatModelSelection';

export type ServerProtocol = 'openai_compat' | 'ollama';

/** Top-level default chat source shown in `Settings -> Connections`. */
export type DefaultChatSource =
  | 'auto'
  | 'local'
  | 'self_hosted'
  | 'openai'
  | 'anthropic'
  | 'google';

export interface SelfHostedServerDraft {
  protocol: ServerProtocol;
  url: string;
  model: string;
  utilityModel: string;
  authHeaderName: string;
}

export const DEFAULT_OPENAI_COMPAT_URL = 'http://localhost:8080';
export const DEFAULT_OLLAMA_URL = 'http://localhost:11434';

export const DEFAULT_CHAT_SOURCE_OPTIONS: ReadonlyArray<{
  value: DefaultChatSource;
  label: string;
}> = [
  { value: 'auto', label: 'Auto — local first, then self-hosted server' },
  { value: 'local', label: 'On this computer only' },
  { value: 'self_hosted', label: 'Self-hosted server' },
  { value: 'openai', label: 'OpenAI' },
  { value: 'anthropic', label: 'Anthropic' },
  { value: 'google', label: 'Google' },
];

export const SERVER_PROTOCOL_OPTIONS: ReadonlyArray<{
  value: ServerProtocol;
  label: string;
  hint: string;
}> = [
  {
    value: 'openai_compat',
    label: 'OpenAI-compatible',
    hint: 'llama.cpp, vLLM, LM Studio, mlx_lm, or any /v1 server',
  },
  {
    value: 'ollama',
    label: 'Ollama',
    hint: 'Ollama native /api server with automatic context sizing',
  },
];

export function remoteServerForProtocol(protocol: ServerProtocol): RemoteServer {
  return protocol === 'openai_compat' ? 'llamaCpp' : 'ollama';
}

export function protocolDefaultUrl(protocol: ServerProtocol): string {
  return protocol === 'openai_compat' ? DEFAULT_OPENAI_COMPAT_URL : DEFAULT_OLLAMA_URL;
}

export function isOllamaConnectionSaved(llm: LLMSettings | null | undefined): boolean {
  if (!llm) return false;
  const url = (llm.ollamaUrl ?? '').trim().replace(/\/+$/, '');
  if (!url) return false;
  return (
    Boolean(llm.ollamaConfigured) ||
    llm.provider === 'ollama' ||
    url !== DEFAULT_OLLAMA_URL ||
    Boolean(llm.ollamaUtilityModel?.trim()) ||
    Boolean(llm.ollamaAuthHeaderName?.trim())
  );
}

export function isOpenAiCompatConnectionSaved(llm: LLMSettings | null | undefined): boolean {
  if (!llm) return false;
  const url = llm.llamaCpp?.url?.trim() ?? '';
  const model = llm.llamaCpp?.model?.trim() ?? '';
  const header = llm.llamaCpp?.authHeaderName?.trim() ?? '';
  return (
    llm.provider === 'llamacpp' ||
    (Boolean(url) && (Boolean(model) || url !== DEFAULT_OPENAI_COMPAT_URL)) ||
    Boolean(header) ||
    llm.learningModel?.kind === 'llama_cpp' ||
    llm.utilityModel?.kind === 'llama_cpp' ||
    llm.verifierModel?.kind === 'llama_cpp'
  );
}

/**
 * Determine which protocol tab should open initially from persisted settings.
 */
export function preferredServerProtocol(
  llm: LLMSettings | null | undefined,
  authValueSet?: RemoteAuthStatusDto,
): ServerProtocol {
  if (!llm) return 'openai_compat';
  if (llm.provider === 'ollama') return 'ollama';
  if (llm.provider === 'llamacpp') return 'openai_compat';
  const hasOpenAi = isOpenAiCompatConnectionSaved(llm) || Boolean(authValueSet?.llamaCpp);
  const hasOllama = isOllamaConnectionSaved(llm) || Boolean(authValueSet?.ollama);
  if (hasOllama && !hasOpenAi) return 'ollama';
  return 'openai_compat';
}

/**
 * Map persisted `LLMSettings['provider']` into the unified `DefaultChatSource`.
 */
export function toDefaultChatSource(
  provider: LLMSettings['provider'] | undefined,
): DefaultChatSource {
  if (!provider || provider === 'auto') return 'auto';
  if (provider === 'local') return 'local';
  if (provider === 'llamacpp' || provider === 'ollama') return 'self_hosted';
  return provider;
}

/**
 * Map a unified `DefaultChatSource` choice back into persisted `LLMSettings` updates.
 */
export function providerUpdatesForChatSource(
  source: DefaultChatSource,
  activeProtocol: ServerProtocol,
): Partial<LLMSettings> {
  if (source === 'self_hosted') {
    return { provider: activeProtocol === 'ollama' ? 'ollama' : 'llamacpp' };
  }
  if (source === 'openai' || source === 'anthropic' || source === 'google') {
    return { provider: source, model: '' };
  }
  return { provider: source };
}

/**
 * Read the saved connection draft for a specific `ServerProtocol`.
 */
export function readServerDraft(
  llm: LLMSettings | null | undefined,
  protocol: ServerProtocol,
): SelfHostedServerDraft {
  if (protocol === 'openai_compat') {
    const saved = llm?.llamaCpp;
    return {
      protocol: 'openai_compat',
      url: saved?.url ?? DEFAULT_OPENAI_COMPAT_URL,
      model: saved?.model ?? '',
      utilityModel:
        llm?.utilityModel?.kind === 'llama_cpp' ? llm.utilityModel.model : '',
      authHeaderName: saved?.authHeaderName ?? '',
    };
  }
  // `llm.model` is shared with cloud providers when a cloud provider is active;
  // don't display a cloud model ID inside the Ollama model field.
  const ollamaModel = llm && !isCloudProvider(llm.provider) ? llm.model ?? '' : '';
  return {
    protocol: 'ollama',
    url: llm?.ollamaUrl || DEFAULT_OLLAMA_URL,
    model: ollamaModel,
    utilityModel: llm?.ollamaUtilityModel ?? '',
    authHeaderName: llm?.ollamaAuthHeaderName ?? '',
  };
}

/**
 * Whether the Self-hosted server card should render for the current provider & settings.
 */
export function shouldShowSelfHostedServer(
  llm: LLMSettings | null | undefined,
  authValueSet?: RemoteAuthStatusDto,
): boolean {
  if (!llm) return false;
  const source = toDefaultChatSource(llm.provider);
  if (source === 'auto' || source === 'self_hosted') return true;
  return (
    isOpenAiCompatConnectionSaved(llm) ||
    isOllamaConnectionSaved(llm) ||
    Boolean(authValueSet?.llamaCpp) ||
    Boolean(authValueSet?.ollama)
  );
}

/**
 * Build the `LLMSettings` patch to persist a `SelfHostedServerDraft`.
 * When `Default chat source` is currently `Self-hosted server`, saving also
 * aligns `llm.provider` with the saved protocol so the user's active server
 * protocol takes effect immediately.
 */
export function buildServerSaveUpdates(
  current: LLMSettings,
  draft: SelfHostedServerDraft,
): Partial<LLMSettings> {
  const url = draft.url.trim();
  const model = draft.model.trim();
  const utilityModel = draft.utilityModel.trim();
  const authHeaderName = draft.authHeaderName.trim();
  const isSelfHostedProvider = current.provider === 'llamacpp' || current.provider === 'ollama';

  if (draft.protocol === 'openai_compat') {
    const updates: Partial<LLMSettings> = {
      llamaCpp: { url, model, authHeaderName },
      ...(isSelfHostedProvider && current.provider !== 'llamacpp'
        ? { provider: 'llamacpp' }
        : {}),
    };
    if (utilityModel) {
      updates.utilityModel = { kind: 'llama_cpp', model: utilityModel };
    } else if (current.utilityModel?.kind === 'llama_cpp') {
      updates.utilityModel = null;
    }
    return updates;
  }

  return {
    ollamaConfigured: true,
    ollamaUrl: url,
    model,
    ollamaUtilityModel: utilityModel,
    ollamaAuthHeaderName: authHeaderName,
    ...(isSelfHostedProvider && current.provider !== 'ollama' ? { provider: 'ollama' } : {}),
  };
}

/**
 * Guess which protocol to probe first from the URL when auto-detecting.
 */
export function likelyProtocolForUrl(url: string, current: ServerProtocol): ServerProtocol {
  const trimmed = url.trim().toLowerCase();
  if (/:11434(\/|$)/.test(trimmed)) return 'ollama';
  if (/\/v1(\/|$)/.test(trimmed) || /:(8000|8080|1234)(\/|$)/.test(trimmed)) {
    return 'openai_compat';
  }
  return current;
}

/**
 * Encode HTTP Basic credentials into a `Basic <base64>` header value using UTF-8 bytes.
 */
export function encodeBasicAuthHeader(username: string, password: string): string {
  const bytes = new TextEncoder().encode(`${username}:${password}`);
  let binary = '';
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return `Basic ${btoa(binary)}`;
}
