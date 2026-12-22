/**
 * Unified self-hosted model server connection editor.
 *
 * Replaces the separate, inconsistent Ollama and llama.cpp cards with a single
 * server connection workflow supporting both OpenAI-compatible (`/v1` —
 * llama.cpp, vLLM, LM Studio, mlx_lm, LiteLLM) and Ollama (`/api/*`) servers,
 * with automatic protocol detection on Test connection and unified Keychain auth.
 */

import { useEffect, useMemo, useRef, useState } from 'react';

import { RefreshCw } from 'lucide-react';

import {
  Button,
  Input,
  SearchableSelect,
  SettingsRow,
  SettingsSection,
  Tabs,
  TabsList,
  TabsTrigger,
  type SearchableOption,
} from '@/components/ui';
import { useApi } from '@/contexts/ApiContext';
import { probeSelfHostedServer } from '@/features/settings/hooks/connectionProbes';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';

import { ServerAuthSection } from './ServerAuthSection';
import { useLlmSettings } from './useLlmSettings';
import {
  buildServerSaveUpdates,
  hasSavedConnectionDetails,
  isOllamaConnectionSaved,
  isOllamaModelSharedWithCloud,
  isOpenAiCompatConnectionSaved,
  isServerDraftDirty,
  OPENAI_COMPAT_URL_PRESETS,
  protocolDefaultUrl,
  providerForProtocol,
  readServerDraft,
  remoteServerForProtocol,
  savedServerAuth,
  SERVER_PROTOCOL_OPTIONS,
  serverAuthHeader,
  serverAuthProblem,
  type SelfHostedServerDraft,
  type ServerAuthDraft,
  type ServerProtocol,
} from '../../model/selfHostedServer';

/** The connection fields edited directly; the header name comes from the auth draft. */
type ConnectionDraft = Omit<SelfHostedServerDraft, 'authHeaderName'>;

export interface SelfHostedServerSectionProps {
  protocol: ServerProtocol;
  onProtocolChange: (next: ServerProtocol) => void;
}

export function SelfHostedServerSection({
  protocol,
  onProtocolChange,
}: SelfHostedServerSectionProps) {
  const api = useApi();
  const {
    llmSettings,
    authValueSet,
    authValueStatus = 'ready',
    saveLlmUpdates,
    saveAuthHeaderValue,
  } = useLlmSettings();

  const [draft, setDraft] = useState<ConnectionDraft>(() => readServerDraft(llmSettings, protocol));
  /** Unsaved authentication edits; `null` shows what is saved. */
  const [authDraft, setAuthDraft] = useState<ServerAuthDraft | null>(null);
  const [discoveredModels, setDiscoveredModels] = useState<string[]>([]);
  const [discoveredEndpoint, setDiscoveredEndpoint] = useState('');
  const [manualModelEntry, setManualModelEntry] = useState(false);
  const [isTesting, setIsTesting] = useState(false);
  const [isSaving, setIsSaving] = useState(false);
  const skipNextProtocolResetRef = useRef(false);

  useEffect(() => {
    if (skipNextProtocolResetRef.current) {
      skipNextProtocolResetRef.current = false;
      return;
    }
    setDraft(readServerDraft(llmSettings, protocol));
    setAuthDraft(null);
    setDiscoveredModels([]);
    setDiscoveredEndpoint('');
    setManualModelEntry(false);
  }, [llmSettings, protocol]);

  const modelOptions = useMemo<SearchableOption[]>(() => {
    const trimmed = draft.model.trim();
    const list: SearchableOption[] = discoveredModels.map((modelName) => ({
      value: modelName,
      label: modelName,
    }));
    if (trimmed && !discoveredModels.includes(trimmed)) {
      list.unshift({ value: trimmed, label: trimmed, description: 'Custom / saved' });
    }
    return list;
  }, [discoveredModels, draft.model]);

  const utilityModelOptions = useMemo<SearchableOption[]>(() => {
    const trimmed = draft.utilityModel.trim();
    const list: SearchableOption[] = [
      {
        value: '',
        label: 'Same as chat model',
        description: 'Reuse the chat model for background tasks',
      },
      ...discoveredModels.map((modelName) => ({
        value: modelName,
        label: modelName,
      })),
    ];
    if (trimmed && !discoveredModels.includes(trimmed)) {
      list.splice(1, 0, { value: trimmed, label: trimmed, description: 'Custom / saved' });
    }
    return list;
  }, [discoveredModels, draft.utilityModel]);

  if (!llmSettings) return null;

  const remoteServer = remoteServerForProtocol(protocol);
  const savedForProtocol = readServerDraft(llmSettings, protocol);
  const savedHeaderName = savedForProtocol.authHeaderName;
  const storedScheme =
    protocol === 'openai_compat' ? authValueSet.llamaCpp : authValueSet.ollama;
  const headerValueStored = storedScheme !== null;
  const savedAuth = savedServerAuth(savedHeaderName, storedScheme);
  const auth = authDraft ?? savedAuth;
  const authHeader = serverAuthHeader(auth);
  // Until Keychain answers, an unchanged saved header name is assumed to have its value.
  const keepsExistingSavedHeader =
    authValueStatus !== 'ready' &&
    Boolean(authHeader.name) &&
    authHeader.name === savedHeaderName.trim();
  const keepsStoredValue =
    (headerValueStored || keepsExistingSavedHeader) && auth.mode === savedAuth.mode;
  const authProblem = serverAuthProblem(auth, keepsStoredValue);

  const trimmedUrl = draft.url.trim();
  const trimmedModel = draft.model.trim();

  const hasSavedOpenAi =
    isOpenAiCompatConnectionSaved(llmSettings) || Boolean(authValueSet.llamaCpp);
  const hasSavedOllama = isOllamaConnectionSaved(llmSettings) || Boolean(authValueSet.ollama);
  const ollamaModelSharedWithCloud =
    protocol === 'ollama' && isOllamaModelSharedWithCloud(llmSettings);
  const isSelfHostedChatSource =
    llmSettings.provider === 'llamacpp' || llmSettings.provider === 'ollama';
  const targetProvider = providerForProtocol(protocol);
  const isActiveChatProtocol = isSelfHostedChatSource && llmSettings.provider === targetProvider;
  const canActivateSavedProtocol =
    isSelfHostedChatSource &&
    !isActiveChatProtocol &&
    hasSavedConnectionDetails(llmSettings, protocol);
  const connection: SelfHostedServerDraft = {
    ...draft,
    protocol,
    authHeaderName: authHeader.name,
  };
  const dirty = isServerDraftDirty(savedForProtocol, connection, authHeader.value);
  const protocolMeta =
    SERVER_PROTOCOL_OPTIONS.find((item) => item.value === protocol) ?? SERVER_PROTOCOL_OPTIONS[0];

  const clearDiscovery = () => {
    setDiscoveredModels([]);
    setDiscoveredEndpoint('');
    setManualModelEntry(false);
  };

  const updateField = (field: keyof Omit<ConnectionDraft, 'protocol'>, value: string) => {
    setDraft((current) => ({ ...current, [field]: value }));
    if (field === 'url') clearDiscovery();
  };

  const handleAuthChange = (next: ServerAuthDraft) => {
    setAuthDraft(next);
    clearDiscovery();
  };

  const handleProtocolSelect = (nextValue: string) => {
    const nextProtocol = nextValue as ServerProtocol;
    if (nextProtocol === protocol) return;
    onProtocolChange(nextProtocol);
  };

  const handleTestConnection = async () => {
    if (!trimmedUrl) {
      toast.error('Enter a server URL first');
      return;
    }
    if (authProblem) {
      toast.error(authProblem);
      return;
    }

    setIsTesting(true);
    try {
      const canFallbackAcrossProtocols = !headerValueStored || Boolean(authHeader.value);
      const result = await probeSelfHostedServer(
        {
          protocol,
          url: trimmedUrl,
          model: trimmedModel,
          authHeaderName: authHeader.name,
          authHeaderValue: authHeader.value,
          allowProtocolFallback: canFallbackAcrossProtocols,
        },
        api,
      );

      if (!result.ok) {
        setDiscoveredModels([]);
        setDiscoveredEndpoint('');
        toast.error("Couldn't reach the model server", {
          message:
            typeof result.details?.details === 'string' ? result.details.details : result.error,
        });
        return;
      }

      const detectedProtocol = result.data.protocol;
      const models = result.data.models;

      if (detectedProtocol !== protocol) {
        skipNextProtocolResetRef.current = true;
        onProtocolChange(detectedProtocol);
      }

      const detectedOllamaBlockedByCloud =
        detectedProtocol === 'ollama' && isOllamaModelSharedWithCloud(llmSettings);
      const detectedSavedDraft =
        detectedProtocol !== protocol ? readServerDraft(llmSettings, detectedProtocol) : null;

      setDraft((current) => {
        const nextUtilityModel = detectedSavedDraft
          ? detectedSavedDraft.utilityModel
          : current.utilityModel;
        if (detectedOllamaBlockedByCloud) {
          return {
            ...current,
            protocol: detectedProtocol,
            url: trimmedUrl,
            model: '',
            utilityModel: nextUtilityModel,
          };
        }
        const currentModel = current.model.trim();
        const nextModel =
          currentModel && (models.length === 0 || models.includes(currentModel))
            ? currentModel
            : (models[0] ?? currentModel);
        return {
          ...current,
          protocol: detectedProtocol,
          url: trimmedUrl,
          model: nextModel,
          utilityModel: nextUtilityModel,
        };
      });
      setDiscoveredModels(models);
      setDiscoveredEndpoint(result.data.endpoint);
      if (models.length > 0) setManualModelEntry(false);

      const protocolLabel =
        detectedProtocol === 'ollama' ? 'Ollama' : 'OpenAI-compatible';
      toast.success(
        result.data.autoDetected
          ? `Connected — detected ${protocolLabel} server (${models.length} ${models.length === 1 ? 'model' : 'models'})`
          : `Connected — ${models.length} ${models.length === 1 ? 'model' : 'models'} available`,
      );
    } catch (error) {
      setDiscoveredModels([]);
      setDiscoveredEndpoint('');
      toast.error("Couldn't reach the model server", { message: String(error) });
    } finally {
      setIsTesting(false);
    }
  };

  const handleSaveConnection = async (options?: { activateForChat?: boolean }) => {
    if (!trimmedUrl) {
      toast.error('Enter a server URL first');
      return;
    }
    if (authProblem) {
      toast.error(authProblem);
      return;
    }

    setIsSaving(true);
    try {
      // The value goes in before the name and comes out after it, so a saved
      // header name never points at a missing value.
      if (authHeader.value && !(await saveAuthHeaderValue(remoteServer, authHeader.value))) return;
      if (!(await saveLlmUpdates(buildServerSaveUpdates(llmSettings, connection, options)))) return;
      if (!authHeader.name && headerValueStored && !(await saveAuthHeaderValue(remoteServer, null))) {
        return;
      }
      setAuthDraft(null);
      toast.success(
        options?.activateForChat ? 'Server saved and set for chat' : 'Server connection saved',
      );
    } finally {
      setIsSaving(false);
    }
  };

  const handleUseForChat = async () => {
    if (dirty) {
      await handleSaveConnection({ activateForChat: true });
      return;
    }
    setIsSaving(true);
    try {
      if (await saveLlmUpdates({ provider: targetProvider })) {
        toast.success(
          protocol === 'ollama'
            ? 'Using Ollama for default chat'
            : 'Using OpenAI-compatible server for default chat',
        );
      }
    } finally {
      setIsSaving(false);
    }
  };

  const handleClearHeader = async () => {
    const clearedHeaderUpdate =
      protocol === 'openai_compat'
        ? {
            llamaCpp: {
              url: trimmedUrl || savedForProtocol.url,
              model: trimmedModel || savedForProtocol.model,
              authHeaderName: '',
            },
          }
        : { ollamaAuthHeaderName: '' };
    if (!(await saveLlmUpdates(clearedHeaderUpdate))) return;
    if (await saveAuthHeaderValue(remoteServer, null)) setAuthDraft(null);
  };

  const busy = isTesting || isSaving;

  return (
    <SettingsSection
      title="Self-hosted server"
      description="Connect a local or remote server such as llama.cpp, Ollama, vLLM, or LM Studio."
    >
      <SettingsRow label="API format" hint={protocolMeta.hint}>
        <Tabs variant="pill" value={protocol} onValueChange={handleProtocolSelect}>
          <TabsList aria-label="Server API format">
            {SERVER_PROTOCOL_OPTIONS.map((option) => {
              const savedBadge =
                (option.value === 'openai_compat' && hasSavedOpenAi) ||
                (option.value === 'ollama' && hasSavedOllama);
              return (
                <TabsTrigger key={option.value} value={option.value} disabled={busy}>
                  <span>{option.label}</span>
                  {savedBadge ? (
                    <span
                      className="ml-1.5 inline-block h-1.5 w-1.5 rounded-full bg-accent"
                      aria-hidden="true"
                    />
                  ) : null}
                </TabsTrigger>
              );
            })}
          </TabsList>
        </Tabs>
      </SettingsRow>

      <SettingsRow
        label="Server URL"
        htmlFor="serverUrl"
        stacked={protocol === 'openai_compat'}
      >
        <div className="w-full min-w-0 space-y-2">
          <Input
            id="serverUrl"
            type="text"
            value={draft.url}
            placeholder={protocolDefaultUrl(protocol)}
            onChange={(event) => updateField('url', event.target.value)}
            disabled={busy}
          />
          {protocol === 'openai_compat' ? (
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="text-xs text-text-muted">Quick fill:</span>
              {OPENAI_COMPAT_URL_PRESETS.map((preset) => {
                const matches = trimmedUrl.replace(/\/+$/, '') === preset.url;
                return (
                  <button
                    key={preset.label}
                    type="button"
                    aria-pressed={matches}
                    disabled={busy}
                    onClick={() => updateField('url', preset.url)}
                    className={cn(
                      'rounded-md border px-2 py-0.5 text-xs transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                      matches
                        ? 'border-accent/35 bg-accent-muted font-medium text-accent'
                        : 'border-border-subtle bg-bg/60 text-text-secondary hover:border-border-default hover:text-text-primary',
                    )}
                  >
                    {preset.label}
                  </button>
                );
              })}
            </div>
          ) : null}
        </div>
      </SettingsRow>

      <SettingsRow
        label="Model"
        htmlFor={ollamaModelSharedWithCloud ? undefined : 'serverModel'}
        hint={
          ollamaModelSharedWithCloud
            ? 'Managed by your cloud provider. Switch Default chat source above to pick an Ollama chat model.'
            : discoveredModels.length > 0
              ? 'Choose a model reported by the server, or enter a model ID manually.'
              : 'Click Load models or Test connection to fetch available models without loading one.'
        }
        stacked={discoveredModels.length > 0 || ollamaModelSharedWithCloud}
      >
        {ollamaModelSharedWithCloud ? (
          <div className="w-full min-w-0 space-y-2">
            <p className="text-xs text-text-muted">
              Cloud provider ({llmSettings.provider}) is active; saving here won&apos;t change it.
            </p>
            {discoveredModels.length > 0 ? (
              <div
                className="flex min-w-0 flex-wrap gap-1.5"
                role="group"
                aria-label="Models reported by server"
              >
                {discoveredModels.map((modelName) => (
                  <span
                    key={modelName}
                    className="max-w-full truncate rounded-md border border-border-subtle bg-surface px-2.5 py-1 font-mono text-xs text-text-secondary"
                  >
                    {modelName}
                  </span>
                ))}
              </div>
            ) : null}
          </div>
        ) : (
          <div className="w-full min-w-0 space-y-2">
            <div className="flex items-center gap-2">
              {discoveredModels.length > 0 && !manualModelEntry ? (
                <SearchableSelect
                  id="serverModel"
                  label="Model"
                  value={draft.model}
                  options={modelOptions}
                  onValueChange={(modelName) => updateField('model', modelName)}
                  disabled={busy}
                  placeholder="Choose a model"
                  searchPlaceholder="Search server models…"
                  className="min-w-0 flex-1"
                />
              ) : (
                <div className="min-w-0 flex-1">
                  <Input
                    id="serverModel"
                    type="text"
                    value={draft.model}
                    placeholder={
                      protocol === 'ollama' ? 'e.g. qwen3:8b' : 'Model ID from the server'
                    }
                    onChange={(event) => updateField('model', event.target.value)}
                    disabled={busy}
                  />
                </div>
              )}
              <Button
                type="button"
                variant="outline"
                disabled={busy || !trimmedUrl}
                onClick={() => void handleTestConnection()}
                aria-label={discoveredModels.length > 0 ? 'Refresh models' : 'Load models'}
              >
                <RefreshCw
                  className={cn('h-3.5 w-3.5', isTesting && 'animate-spin')}
                  aria-hidden="true"
                />
                <span>{discoveredModels.length > 0 ? 'Refresh' : 'Load models'}</span>
              </Button>
            </div>
            {discoveredModels.length > 0 ? (
              <div className="text-xs">
                <button
                  type="button"
                  disabled={busy}
                  className="text-text-secondary transition-colors duration-fast hover:text-text-primary"
                  onClick={() => setManualModelEntry((current) => !current)}
                >
                  {manualModelEntry ? 'Choose from available models' : 'Enter a model ID manually'}
                </button>
              </div>
            ) : null}
          </div>
        )}
      </SettingsRow>

      <SettingsRow
        label="Utility model"
        hint="Optional faster model for background tasks. Blank uses the chat model."
        htmlFor="serverUtilityModel"
      >
        {discoveredModels.length > 0 && !manualModelEntry ? (
          <SearchableSelect
            id="serverUtilityModel"
            label="Utility model"
            value={draft.utilityModel}
            options={utilityModelOptions}
            onValueChange={(modelName) => updateField('utilityModel', modelName)}
            disabled={busy}
            placeholder="Same as chat model"
            searchPlaceholder="Search server models…"
            className="w-full"
          />
        ) : (
          <Input
            id="serverUtilityModel"
            type="text"
            value={draft.utilityModel}
            placeholder="Optional — reuses chat model if blank"
            onChange={(event) => updateField('utilityModel', event.target.value)}
            disabled={busy}
          />
        )}
      </SettingsRow>

      <ServerAuthSection
        auth={auth}
        savedHeaderName={savedHeaderName}
        headerValueStored={headerValueStored}
        keepsStoredValue={keepsStoredValue}
        authValueStatus={authValueStatus}
        problem={authProblem}
        disabled={busy}
        onChange={handleAuthChange}
        onClearHeader={handleClearHeader}
      />

      <div className="flex flex-wrap items-center justify-between gap-2 py-3">
        <div className="flex min-w-0 flex-wrap items-center gap-2 text-xs text-text-muted">
          {isActiveChatProtocol ? (
            <span className="rounded-md bg-accent-muted px-2 py-0.5 font-medium text-accent">
              Active for chat
            </span>
          ) : null}
          {dirty ? <span className="text-text-secondary">Unsaved changes</span> : null}
          {discoveredEndpoint
            ? `${discoveredModels.length} ${discoveredModels.length === 1 ? 'model' : 'models'} from ${discoveredEndpoint}`
            : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            disabled={busy}
            onClick={() => void handleTestConnection()}
          >
            {isTesting ? 'Testing…' : 'Test connection'}
          </Button>
          {isSelfHostedChatSource && !isActiveChatProtocol && (canActivateSavedProtocol || dirty) ? (
            <Button
              type="button"
              variant="outline"
              disabled={busy || (dirty && !trimmedUrl)}
              onClick={() => void handleUseForChat()}
            >
              {dirty ? 'Save & use for chat' : 'Use for chat'}
            </Button>
          ) : null}
          <Button
            type="button"
            variant="outline"
            disabled={busy || !trimmedUrl}
            onClick={() => void handleSaveConnection()}
          >
            {isSaving ? 'Saving…' : 'Save connection'}
          </Button>
        </div>
      </div>
    </SettingsSection>
  );
}
