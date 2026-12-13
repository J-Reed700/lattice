/**
 * Connections settings — default chat source, cloud provider keys, and unified
 * self-hosted server configuration.
 *
 * Role assignments across Chat, Utility, Embedding, Learning, and Verifier live
 * in `Models & Roles`; conversation memory, verification, prompts, and sampling
 * live in `Behavior & Tuning`.
 */

import { useEffect, useRef, useState } from 'react';

import { ArrowUpRight } from 'lucide-react';

import { Button, PageHeader, SettingsRow, SettingsSection } from '@/components/ui';
import { isCloudProvider } from '@/utils/chatModelSelection';

import { CloudConnection } from './CloudConnection';
import { SelfHostedServerSection } from './SelfHostedServerSection';
import { useLlmSettings } from './useLlmSettings';
import {
  DEFAULT_CHAT_SOURCE_OPTIONS,
  isOllamaConnectionSaved,
  preferredServerProtocol,
  providerUpdatesForChatSource,
  shouldShowSelfHostedServer,
  toDefaultChatSource,
  type DefaultChatSource,
  type ServerProtocol,
} from '../../model/selfHostedServer';
import { SettingsSelect } from '../SettingControls';

export function ChatTab() {
  const { llmSettings, isLoading, authValueSet, saveLlmUpdates, reload } = useLlmSettings();

  const [protocol, setProtocol] = useState<ServerProtocol>(() =>
    preferredServerProtocol(llmSettings, authValueSet),
  );
  const initializedFromSettingsRef = useRef(Boolean(llmSettings));

  useEffect(() => {
    if (!llmSettings) return;
    if (!initializedFromSettingsRef.current) {
      initializedFromSettingsRef.current = true;
      setProtocol(preferredServerProtocol(llmSettings, authValueSet));
      return;
    }
    if (llmSettings.provider === 'ollama') {
      setProtocol('ollama');
    } else if (llmSettings.provider === 'llamacpp') {
      setProtocol('openai_compat');
    }
  }, [llmSettings, authValueSet]);

  const provider = llmSettings?.provider ?? 'auto';
  const chatSource = toDefaultChatSource(provider);
  const showSelfHosted = shouldShowSelfHostedServer(llmSettings, authValueSet);

  const openModelsAndRoles = () => {
    window.dispatchEvent(
      new CustomEvent('settings:navigate-tab', { detail: { tab: 'downloaded-models' } }),
    );
  };

  const handleProtocolChange = (
    nextProtocol: ServerProtocol,
    options?: { fromAutoDetect?: boolean },
  ) => {
    setProtocol(nextProtocol);
    if (options?.fromAutoDetect || !llmSettings) return;
    if (chatSource === 'self_hosted') {
      const targetHasSavedModel =
        nextProtocol === 'ollama'
          ? isOllamaConnectionSaved(llmSettings) && Boolean(llmSettings.model.trim())
          : Boolean(llmSettings.llamaCpp?.url.trim() && llmSettings.llamaCpp?.model.trim());
      const targetProvider = nextProtocol === 'ollama' ? 'ollama' : 'llamacpp';
      if (targetHasSavedModel && provider !== targetProvider) {
        void saveLlmUpdates({ provider: targetProvider });
      }
    }
  };

  return (
    <>
      <PageHeader
        title="Connections"
        description="Choose your default chat source and connect self-hosted model servers or cloud APIs."
        actions={
          <Button type="button" variant="outline" onClick={openModelsAndRoles}>
            Models &amp; Roles
            <ArrowUpRight className="ml-2 h-4 w-4" aria-hidden="true" />
          </Button>
        }
      />

      <SettingsSection title="Default chat source">
        {isLoading ? (
          <div className="border-b border-border-subtle py-3 text-sm text-text-muted">
            Loading…
          </div>
        ) : !llmSettings ? (
          <div className="flex items-center gap-3 border-b border-border-subtle py-3">
            <p className="text-sm text-text-muted">Couldn&apos;t read connection settings.</p>
            <Button type="button" variant="outline" size="sm" onClick={reload}>
              Retry
            </Button>
          </div>
        ) : (
          <SettingsRow
            label="Default chat source"
            hint="Used by new conversations unless a specific model is chosen in the chat."
            htmlFor="chatProvider"
          >
            <SettingsSelect
              id="chatProvider"
              value={chatSource}
              onValueChange={(next) => {
                const nextSource = next as DefaultChatSource;
                void saveLlmUpdates(providerUpdatesForChatSource(nextSource, protocol));
              }}
              options={[...DEFAULT_CHAT_SOURCE_OPTIONS]}
            />
          </SettingsRow>
        )}
      </SettingsSection>

      {llmSettings && isCloudProvider(provider) ? (
        <CloudConnection
          key={provider}
          provider={provider}
          model={llmSettings.model}
          onSaveModel={(model) => saveLlmUpdates({ model })}
        />
      ) : null}

      {llmSettings && showSelfHosted ? (
        <SelfHostedServerSection
          protocol={protocol}
          onProtocolChange={handleProtocolChange}
        />
      ) : null}
    </>
  );
}
