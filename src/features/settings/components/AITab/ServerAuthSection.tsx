/**
 * HTTP authentication editor for self-hosted model servers.
 *
 * Presents a focused authentication-method selector (`None`, `API key`,
 * `Basic auth`, `Custom header`) so common setups stay uncluttered while
 * supporting Bearer tokens (`llama-server --api-key`, vLLM, LiteLLM, OpenRouter),
 * Basic Auth reverse proxies, and arbitrary proxy headers (`X-API-Key`,
 * `CF-Access-Client-Secret`, etc.), all backed by OS Keychain storage.
 *
 * Fully controlled: the parent owns the `ServerAuthDraft` and commits it with
 * the rest of the connection on Save.
 */

import { Button, Input, SettingsRow, Tabs, TabsList, TabsTrigger } from '@/components/ui';

import {
  blankServerAuth,
  SERVER_AUTH_MODE_OPTIONS,
  type ServerAuthDraft,
  type ServerAuthMode,
} from '../../model/selfHostedServer';

import type { RemoteAuthStatusState } from './useLlmSettings';

export interface ServerAuthSectionProps {
  auth: ServerAuthDraft;
  savedHeaderName: string;
  headerValueStored: boolean;
  /** Whether saving `auth` with an empty input keeps the stored value. */
  keepsStoredValue: boolean;
  authValueStatus: RemoteAuthStatusState;
  /** Why `auth` can't be saved yet, from `serverAuthProblem`. */
  problem: string | null;
  disabled?: boolean;
  onChange: (next: ServerAuthDraft) => void;
  onClearHeader: () => Promise<void>;
}

const INPUT_PANEL = 'mt-2 space-y-2 rounded-lg border border-border-subtle bg-bg/60 p-3';

export function ServerAuthSection({
  auth,
  savedHeaderName,
  headerValueStored,
  keepsStoredValue,
  authValueStatus,
  problem,
  disabled = false,
  onChange,
  onClearHeader,
}: ServerAuthSectionProps) {
  const hasSavedHeaderName = Boolean(savedHeaderName.trim());
  const hasSavedHeader = hasSavedHeaderName || headerValueStored;
  const authStatusKnown = authValueStatus === 'ready';

  const statusHint =
    authStatusKnown && !headerValueStored && hasSavedHeaderName
      ? 'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.'
      : authValueStatus === 'loading' && hasSavedHeaderName
        ? 'Checking Keychain for the saved header value…'
        : authValueStatus === 'error' && hasSavedHeaderName
          ? 'Couldn’t check Keychain status. Saved header settings are preserved.'
          : problem;
  const modeHint =
    auth.mode !== 'none'
      ? undefined
      : hasSavedHeader
        ? 'Save the connection to stop sending the saved header.'
        : 'Optional — leave on None for unauthenticated local servers.';

  const storedPlaceholder = keepsStoredValue
    ? authStatusKnown
      ? 'Value is set. Type to replace it'
      : authValueStatus === 'loading'
        ? 'Checking Keychain…'
        : 'Keychain status unavailable. Type to replace'
    : undefined;

  const handleModeChange = (nextValue: string) => {
    const nextMode = nextValue as ServerAuthMode;
    if (nextMode !== auth.mode) onChange(blankServerAuth(nextMode, savedHeaderName));
  };

  return (
    <SettingsRow label="Authentication" hint={statusHint ?? modeHint} stacked>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <Tabs variant="pill" value={auth.mode} onValueChange={handleModeChange}>
          <TabsList aria-label="Authentication method">
            {SERVER_AUTH_MODE_OPTIONS.map((option) => (
              <TabsTrigger key={option.value} value={option.value} disabled={disabled}>
                {option.label}
              </TabsTrigger>
            ))}
          </TabsList>
        </Tabs>

        {authStatusKnown && hasSavedHeader ? (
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

      {auth.mode === 'api_key' ? (
        <div className={INPUT_PANEL}>
          <Input
            type="password"
            autoComplete="off"
            value={auth.key}
            onChange={(event) => onChange({ ...auth, key: event.target.value })}
            placeholder={storedPlaceholder ?? 'API key or bearer token (e.g. sk-…)'}
            aria-label="Server API key"
            disabled={disabled}
          />
          <p className="text-xs text-text-muted">
            Sent as <code className="font-mono">Authorization: Bearer &lt;key&gt;</code> and
            stored in your system keychain.
          </p>
        </div>
      ) : null}

      {auth.mode === 'basic' ? (
        <div className={INPUT_PANEL}>
          <div className="flex flex-wrap gap-2">
            <div className="min-w-[10rem] flex-1">
              <Input
                type="text"
                autoComplete="off"
                value={auth.username}
                onChange={(event) => onChange({ ...auth, username: event.target.value })}
                placeholder={storedPlaceholder ?? 'Username'}
                aria-label="Basic auth username"
                disabled={disabled}
              />
            </div>
            <div className="min-w-[10rem] flex-1">
              <Input
                type="password"
                autoComplete="off"
                value={auth.password}
                onChange={(event) => onChange({ ...auth, password: event.target.value })}
                placeholder="Password"
                aria-label="Basic auth password"
                disabled={disabled}
              />
            </div>
          </div>
          <p className="text-xs text-text-muted">
            Saved as an <code className="font-mono">Authorization: Basic</code> header in your
            system keychain. Your raw password is not stored.
          </p>
        </div>
      ) : null}

      {auth.mode === 'custom_header' ? (
        <div className={INPUT_PANEL}>
          <div className="flex flex-wrap gap-2">
            <div className="min-w-[12rem] flex-1">
              <Input
                type="text"
                value={auth.name}
                onChange={(event) => onChange({ ...auth, name: event.target.value })}
                placeholder="Header name (e.g. X-API-Key)"
                aria-label="Auth header name"
                disabled={disabled}
              />
            </div>
            <div className="min-w-[12rem] flex-1">
              <Input
                type="password"
                autoComplete="off"
                value={auth.value}
                onChange={(event) => onChange({ ...auth, value: event.target.value })}
                placeholder={storedPlaceholder ?? 'Header value'}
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
  );
}
