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

import type { RemoteAuthStatusDto, RemoteServer, StoredAuthScheme } from '@/lib/bindings';
import type { LLMSettings } from '@/types/api/settings';
import { isCloudProvider } from '@/utils/chatModelSelection';

export type ServerProtocol = 'openai_compat' | 'ollama';

/** Authentication methods supported for self-hosted model servers. */
export type ServerAuthMode = 'none' | 'api_key' | 'basic' | 'custom_header';

export const SERVER_AUTH_MODE_OPTIONS: ReadonlyArray<{
  value: ServerAuthMode;
  label: string;
}> = [
  { value: 'none', label: 'None' },
  { value: 'api_key', label: 'API key' },
  { value: 'basic', label: 'Basic auth' },
  { value: 'custom_header', label: 'Custom header' },
];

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

/** Default local addresses of common OpenAI-compatible servers. */
export const OPENAI_COMPAT_URL_PRESETS: ReadonlyArray<{
  label: string;
  url: string;
}> = [
  { label: 'llama.cpp', url: DEFAULT_OPENAI_COMPAT_URL },
  { label: 'LM Studio', url: 'http://localhost:1234' },
  { label: 'vLLM', url: 'http://localhost:8000' },
];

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

export function providerForProtocol(protocol: ServerProtocol): 'llamacpp' | 'ollama' {
  return protocol === 'ollama' ? 'ollama' : 'llamacpp';
}

export function protocolDefaultUrl(protocol: ServerProtocol): string {
  return protocol === 'openai_compat' ? DEFAULT_OPENAI_COMPAT_URL : DEFAULT_OLLAMA_URL;
}

/**
 * Ollama's default chat model shares `llm.model` with active cloud providers
 * (`openai`, `anthropic`, `google`). When a cloud provider is active, Ollama
 * saves must never overwrite `llm.model`.
 */
export function isOllamaModelSharedWithCloud(llm: LLMSettings | null | undefined): boolean {
  return Boolean(llm && isCloudProvider(llm.provider));
}

export function hasSavedConnectionDetails(
  llm: LLMSettings | null | undefined,
  protocol: ServerProtocol,
): boolean {
  if (!llm) return false;
  if (protocol === 'openai_compat') {
    const url = (llm.llamaCpp?.url ?? '').trim().replace(/\/+$/, '');
    const model = llm.llamaCpp?.model?.trim() ?? '';
    const header = llm.llamaCpp?.authHeaderName?.trim() ?? '';
    return (
      (Boolean(url) && (Boolean(model) || url !== DEFAULT_OPENAI_COMPAT_URL)) ||
      Boolean(header) ||
      llm.learningModel?.kind === 'llama_cpp' ||
      llm.utilityModel?.kind === 'llama_cpp' ||
      llm.verifierModel?.kind === 'llama_cpp'
    );
  }
  const url = (llm.ollamaUrl ?? '').trim().replace(/\/+$/, '');
  if (!url) return false;
  return (
    Boolean(llm.ollamaConfigured) ||
    url !== DEFAULT_OLLAMA_URL ||
    Boolean(llm.ollamaUtilityModel?.trim()) ||
    Boolean(llm.ollamaAuthHeaderName?.trim())
  );
}

export function isOllamaConnectionSaved(llm: LLMSettings | null | undefined): boolean {
  if (!llm) return false;
  return llm.provider === 'ollama' || hasSavedConnectionDetails(llm, 'ollama');
}

export function isOpenAiCompatConnectionSaved(llm: LLMSettings | null | undefined): boolean {
  if (!llm) return false;
  return llm.provider === 'llamacpp' || hasSavedConnectionDetails(llm, 'openai_compat');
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

export function isServerDraftDirty(
  saved: SelfHostedServerDraft,
  draft: SelfHostedServerDraft,
  headerValueDraft: string,
): boolean {
  return (
    saved.url.trim() !== draft.url.trim() ||
    saved.model.trim() !== draft.model.trim() ||
    saved.utilityModel.trim() !== draft.utilityModel.trim() ||
    saved.authHeaderName.trim() !== draft.authHeaderName.trim() ||
    headerValueDraft.trim().length > 0
  );
}

export interface BuildServerSaveOptions {
  /**
   * Explicitly switch `llm.provider` to this protocol when the user clicks
   * "Use for chat". Without this flag, saving a sibling self-hosted protocol
   * never hijacks an already-configured active self-hosted chat server.
   */
  activateForChat?: boolean;
}

/**
 * Build the `LLMSettings` patch to persist a `SelfHostedServerDraft`.
 *
 * Safeguards:
 * - Never overwrites `llm.model` when saving Ollama while a cloud provider is
 *   active (since Ollama and cloud providers share `llm.model`).
 * - Never switches `llm.provider` away from an already-configured self-hosted
 *   server unless `activateForChat` is explicitly requested; only auto-aligns
 *   on initial setup when the currently active self-hosted slot has no saved
 *   connection details yet.
 */
export function buildServerSaveUpdates(
  current: LLMSettings,
  draft: SelfHostedServerDraft,
  options?: BuildServerSaveOptions,
): Partial<LLMSettings> {
  const url = draft.url.trim();
  const model = draft.model.trim();
  const utilityModel = draft.utilityModel.trim();
  const authHeaderName = draft.authHeaderName.trim();
  const targetProvider = providerForProtocol(draft.protocol);
  const isSelfHostedProvider = current.provider === 'llamacpp' || current.provider === 'ollama';
  const currentActiveProtocol: ServerProtocol | null =
    current.provider === 'ollama'
      ? 'ollama'
      : current.provider === 'llamacpp'
        ? 'openai_compat'
        : null;
  const shouldSwitchProvider =
    Boolean(options?.activateForChat) ||
    (isSelfHostedProvider &&
      current.provider !== targetProvider &&
      currentActiveProtocol !== null &&
      !hasSavedConnectionDetails(current, currentActiveProtocol));

  if (draft.protocol === 'openai_compat') {
    const updates: Partial<LLMSettings> = {
      llamaCpp: { url, model, authHeaderName },
      ...(shouldSwitchProvider && current.provider !== 'llamacpp' ? { provider: 'llamacpp' } : {}),
    };
    if (utilityModel) {
      updates.utilityModel = { kind: 'llama_cpp', model: utilityModel };
    } else if (current.utilityModel?.kind === 'llama_cpp') {
      updates.utilityModel = null;
    }
    return updates;
  }

  const updates: Partial<LLMSettings> = {
    ollamaConfigured: true,
    ollamaUrl: url,
    ollamaUtilityModel: utilityModel,
    ollamaAuthHeaderName: authHeaderName,
    ...(shouldSwitchProvider && current.provider !== 'ollama' ? { provider: 'ollama' } : {}),
  };
  if (!isOllamaModelSharedWithCloud(current)) {
    updates.model = model;
  }
  return updates;
}

/**
 * What the authentication editor holds for one server. Only the method and
 * what the user has typed live here: a stored value is write-only, so every
 * input starts empty.
 */
export type ServerAuthDraft =
  | { mode: 'none' }
  | { mode: 'api_key'; key: string }
  | { mode: 'basic'; username: string; password: string }
  | { mode: 'custom_header'; name: string; value: string };

/** The header a `ServerAuthDraft` sends. */
export interface ServerAuthHeader {
  /** Header name to save; empty for no header. */
  name: string;
  /** Newly typed value to store; empty keeps the stored value, if any. */
  value: string;
}

const AUTHORIZATION = 'Authorization';

/** An editor for `mode` with nothing typed; a custom header starts from the saved name. */
export function blankServerAuth(mode: ServerAuthMode, savedHeaderName: string): ServerAuthDraft {
  switch (mode) {
    case 'none':
      return { mode };
    case 'api_key':
      return { mode, key: '' };
    case 'basic':
      return { mode, username: '', password: '' };
    case 'custom_header':
      return { mode, name: savedHeaderName.trim(), value: '' };
  }
}

/**
 * The editor showing what is saved: an `Authorization` header is an API key or
 * Basic auth by the scheme of its stored value; any other header is custom.
 */
export function savedServerAuth(
  headerName: string,
  storedScheme: StoredAuthScheme | null,
): ServerAuthDraft {
  const name = headerName.trim();
  if (!name && !storedScheme) return blankServerAuth('none', name);
  if (name.toLowerCase() === AUTHORIZATION.toLowerCase()) {
    if (storedScheme === 'basic') return blankServerAuth('basic', name);
    if (storedScheme !== 'other') return blankServerAuth('api_key', name);
  }
  return blankServerAuth('custom_header', name);
}

export function serverAuthHeader(auth: ServerAuthDraft): ServerAuthHeader {
  switch (auth.mode) {
    case 'none':
      return { name: '', value: '' };
    case 'api_key':
      return { name: AUTHORIZATION, value: formatBearerAuthHeader(auth.key) };
    case 'basic':
      return {
        name: AUTHORIZATION,
        value: auth.username.trim() ? encodeBasicAuthHeader(auth.username, auth.password) : '',
      };
    case 'custom_header':
      return { name: auth.name.trim(), value: auth.value.trim() };
  }
}

/**
 * Why `auth` can't be tested or saved yet, or `null` when it can.
 * `keepsStoredValue` says whether the stored value stands in for an empty
 * input, which holds only while the method is the saved one.
 */
export function serverAuthProblem(auth: ServerAuthDraft, keepsStoredValue: boolean): string | null {
  const { name, value } = serverAuthHeader(auth);
  switch (auth.mode) {
    case 'none':
      return null;
    case 'api_key':
      return value || keepsStoredValue ? null : 'Enter an API key, or choose None.';
    case 'basic':
      if (value) return null;
      if (auth.password) return 'Enter a username for Basic auth.';
      return keepsStoredValue ? null : 'Enter a username and password, or choose None.';
    case 'custom_header':
      if (value && !name) return 'Enter the header name.';
      if (name && !value && !keepsStoredValue) return 'Enter the header value.';
      return null;
  }
}

/**
 * Format an API key / bearer token into an `Authorization` header value without
 * double-prefixing `Bearer ` when the user pastes a full header value.
 */
export function formatBearerAuthHeader(token: string): string {
  const credentials = token.trim().replace(/^bearer(?:\s+|$)/i, '');
  return credentials ? `Bearer ${credentials}` : '';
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
