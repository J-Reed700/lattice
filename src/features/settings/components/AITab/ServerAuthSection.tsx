/**
 * Reusable HTTP authentication editor for self-hosted model servers.
 *
 * Presents a focused authentication-method selector (`None`, `API key`,
 * `Basic auth`, `Custom header`) so common setups stay uncluttered while
 * supporting Bearer tokens (`llama-server --api-key`, vLLM, LiteLLM, OpenRouter),
 * Basic Auth reverse proxies, and arbitrary proxy headers (`X-API-Key`,
 * `CF-Access-Client-Secret`, etc.), all backed by OS Keychain storage.
 */

import { useEffect, useState } from 'react';

import { Button, Input, SettingsRow, Tabs, TabsList, TabsTrigger } from '@/components/ui';
import { toast } from '@/stores/toastStore';

import {
  encodeBasicAuthHeader,
  formatBearerAuthHeader,
  inferServerAuthMode,
  SERVER_AUTH_MODE_OPTIONS,
  type ServerAuthMode,
} from '../../model/selfHostedServer';

import type { RemoteAuthStatusState } from './useLlmSettings';

export interface ServerAuthSectionProps {
  headerNameDraft: string;
  headerValueDraft: string;
  savedHeaderName: string;
  headerValueStored: boolean;
  authValueStatus: RemoteAuthStatusState;
  disabled?: boolean;
  onHeaderNameChange: (next: string) => void;
  onHeaderValueChange: (next: string) => void;
  onApplyBasicAuth: (encodedValue: string) => Promise<void>;
  onClearHeader: () => Promise<void>;
}

export function ServerAuthSection({
  headerNameDraft,
  headerValueDraft,
  savedHeaderName,
  headerValueStored,
  authValueStatus,
  disabled = false,
  onHeaderNameChange,
  onHeaderValueChange,
  onApplyBasicAuth,
  onClearHeader,
}: ServerAuthSectionProps) {
  const hasSavedHeaderName = Boolean(savedHeaderName.trim());
  const [mode, setMode] = useState<ServerAuthMode>(() =>
    inferServerAuthMode(headerNameDraft || savedHeaderName, headerValueStored),
  );
  const [apiKeyDraft, setApiKeyDraft] = useState('');
  const [basicUser, setBasicUser] = useState('');
  const [basicPass, setBasicPass] = useState('');

  // Re-sync selected mode when switching between protocols or after settings load/clear.
  useEffect(() => {
    const inferred = inferServerAuthMode(savedHeaderName, headerValueStored);
    setMode(inferred);
    setApiKeyDraft('');
    setBasicUser('');
    setBasicPass('');
  }, [savedHeaderName, headerValueStored]);

  // Clear local API-key input when the parent clears the header value after a save.
  useEffect(() => {
    if (!headerValueDraft) {
      setApiKeyDraft('');
    }
  }, [headerValueDraft]);

  const trimmedName = headerNameDraft.trim();
  const trimmedValue = headerValueDraft.trim();
  const authStatusKnown = authValueStatus === 'ready';
  const isHalfConfigured = authStatusKnown && !headerValueStored && hasSavedHeaderName;
  const showClearHeader = authStatusKnown && (headerValueStored || hasSavedHeaderName);
  const keepsExistingSavedHeader =
    !authStatusKnown && hasSavedHeaderName && trimmedName === savedHeaderName.trim();
  const isPartialDraft =
    (trimmedName !== '' &&
      trimmedValue === '' &&
      !headerValueStored &&
      !keepsExistingSavedHeader) ||
    (trimmedName === '' && trimmedValue !== '');

  const statusHint = isHalfConfigured
    ? 'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.'
    : authValueStatus === 'loading' && hasSavedHeaderName
      ? 'Checking Keychain for the saved header value…'
      : authValueStatus === 'error' && hasSavedHeaderName
        ? 'Couldn’t check Keychain status. Saved header settings are preserved.'
        : isPartialDraft
          ? 'Fill in both header name and value, or clear both.'
          : undefined;

  const handleModeChange = (nextValue: string) => {
    const nextMode = nextValue as ServerAuthMode;
    if (nextMode === mode) return;
    setMode(nextMode);
    setApiKeyDraft('');
    setBasicPass('');
    onHeaderValueChange('');

    if (nextMode === 'none') {
      if (!hasSavedHeaderName && !headerValueStored) {
        onHeaderNameChange('');
      }
      return;
    }

    if (nextMode === 'api_key' || nextMode === 'basic') {
      if (!hasSavedHeaderName) {
        onHeaderNameChange('');
      }
      return;
    }

    // Custom header: preserve any saved header name, otherwise start clean for user entry.
    onHeaderNameChange(savedHeaderName);
  };

  const handleApiKeyChange = (rawValue: string) => {
    setApiKeyDraft(rawValue);
    const formatted = formatBearerAuthHeader(rawValue);
    if (formatted) {
      onHeaderNameChange('Authorization');
      onHeaderValueChange(formatted);
    } else {
      onHeaderNameChange(savedHeaderName);
      onHeaderValueChange('');
    }
  };

  const handleBasicFieldChange = (nextUser: string, nextPass: string) => {
    setBasicUser(nextUser);
    setBasicPass(nextPass);
    if (nextUser.trim()) {
      onHeaderNameChange('Authorization');
      onHeaderValueChange(encodeBasicAuthHeader(nextUser, nextPass));
    } else {
      onHeaderNameChange(savedHeaderName);
      onHeaderValueChange('');
    }
  };

  const handleSetBasicAuth = () => {
    if (!basicUser.trim()) {
      toast.error('Enter a username for basic auth');
      return;
    }
    const encoded = encodeBasicAuthHeader(basicUser, basicPass);
    setBasicPass('');
    void onApplyBasicAuth(encoded);
  };

  const valuePlaceholder = headerValueStored
    ? 'Value is set. Type to replace it'
    : authValueStatus === 'loading' && hasSavedHeaderName
      ? 'Checking Keychain…'
      : authValueStatus === 'error' && hasSavedHeaderName
        ? 'Keychain status unavailable. Type to replace'
        : undefined;

  return (
    <>
      <SettingsRow
        label="Authentication"
        hint={
          statusHint ??
          (mode === 'none'
            ? hasSavedHeaderName || headerValueStored
              ? 'Saved authentication stays active until you click Clear header.'
              : 'Optional — leave on None for unauthenticated local servers.'
            : undefined)
        }
        stacked
      >
        <div className="flex flex-wrap items-center justify-between gap-2">
          <Tabs variant="pill" value={mode} onValueChange={handleModeChange}>
            <TabsList aria-label="Authentication method">
              {SERVER_AUTH_MODE_OPTIONS.map((option) => (
                <TabsTrigger key={option.value} value={option.value} disabled={disabled}>
                  {option.label}
                </TabsTrigger>
              ))}
            </TabsList>
          </Tabs>

          {showClearHeader ? (
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={disabled}
              onClick={() => void onClearHeader()}
            >
              Clear header
            </Button>
          ) : null}
        </div>

        {mode === 'api_key' ? (
          <div className="mt-2 space-y-1.5 rounded-lg border border-border-subtle bg-bg/60 p-3">
            <Input
              type="password"
              autoComplete="off"
              value={apiKeyDraft}
              onChange={(event) => handleApiKeyChange(event.target.value)}
              placeholder={valuePlaceholder ?? 'API key or bearer token (e.g. sk-…)'}
              aria-label="Server API key"
              disabled={disabled}
            />
            <p className="text-xs text-text-muted">
              Sent as <code className="font-mono">Authorization: Bearer &lt;key&gt;</code> and
              stored in your system keychain.
            </p>
          </div>
        ) : null}

        {mode === 'basic' ? (
          <div className="mt-2 space-y-2 rounded-lg border border-border-subtle bg-bg/60 p-3">
            <div className="flex flex-wrap gap-2">
              <div className="min-w-[10rem] flex-1">
                <Input
                  type="text"
                  value={basicUser}
                  onChange={(event) => handleBasicFieldChange(event.target.value, basicPass)}
                  placeholder="Username"
                  aria-label="Basic auth username"
                  disabled={disabled}
                />
              </div>
              <div className="min-w-[10rem] flex-1">
                <Input
                  type="password"
                  autoComplete="off"
                  value={basicPass}
                  onChange={(event) => handleBasicFieldChange(basicUser, event.target.value)}
                  placeholder="Password"
                  aria-label="Basic auth password"
                  disabled={disabled}
                />
              </div>
              <Button
                type="button"
                variant="outline"
                disabled={disabled}
                onClick={handleSetBasicAuth}
              >
                Set header
              </Button>
            </div>
            <p className="text-xs text-text-muted">
              Builds an <code className="font-mono">Authorization: Basic</code> header in Keychain.
              Your raw password is not stored.
            </p>
          </div>
        ) : null}

        {mode === 'custom_header' ? (
          <div className="mt-2 space-y-2 rounded-lg border border-border-subtle bg-bg/60 p-3">
            <div className="flex flex-wrap gap-2">
              <div className="min-w-[12rem] flex-1">
                <Input
                  type="text"
                  value={headerNameDraft}
                  onChange={(event) => onHeaderNameChange(event.target.value)}
                  placeholder="Header name (e.g. X-API-Key)"
                  aria-label="Auth header name"
                  disabled={disabled}
                />
              </div>
              <div className="min-w-[12rem] flex-1">
                <Input
                  type="password"
                  autoComplete="off"
                  value={headerValueDraft}
                  onChange={(event) => onHeaderValueChange(event.target.value)}
                  placeholder={valuePlaceholder ?? 'Header value'}
                  aria-label="Auth header value"
                  disabled={disabled}
                />
              </div>
            </div>
            <p className="text-xs text-text-muted">
              For reverse-proxy or gateway headers such as{' '}
              <code className="font-mono">X-API-Key</code>,{' '}
              <code className="font-mono">api-key</code>, or{' '}
              <code className="font-mono">CF-Access-Client-Secret</code>.
            </p>
          </div>
        ) : null}
      </SettingsRow>
    </>
  );
}
