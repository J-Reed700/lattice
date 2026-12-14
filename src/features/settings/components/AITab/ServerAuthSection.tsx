/**
 * Reusable HTTP authentication editor for self-hosted model servers.
 *
 * Handles custom header name + write-only Keychain header value, Keychain
 * half-configured state warnings, `Clear header` recovery, and a Basic Auth
 * builder without coupling to any specific server protocol.
 */

import { useEffect, useState } from 'react';

import { Button, Input, SettingsRow } from '@/components/ui';
import { toast } from '@/stores/toastStore';

import { encodeBasicAuthHeader } from '../../model/selfHostedServer';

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
  const [expanded, setExpanded] = useState(
    () => hasSavedHeaderName || headerValueStored || Boolean(headerNameDraft.trim()),
  );
  const [basicUser, setBasicUser] = useState('');
  const [basicPass, setBasicPass] = useState('');

  useEffect(() => {
    if (hasSavedHeaderName || headerValueStored) {
      setExpanded(true);
    }
  }, [hasSavedHeaderName, headerValueStored]);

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

  const hint = isHalfConfigured
    ? 'Auth header name is saved without a value in Keychain. Enter a value or click Clear header.'
    : authValueStatus === 'loading' && hasSavedHeaderName
      ? 'Checking Keychain for the saved header value…'
      : authValueStatus === 'error' && hasSavedHeaderName
        ? 'Couldn’t check Keychain status. Saved header settings are preserved.'
        : isPartialDraft
          ? 'Fill in both header name and value, or clear both.'
          : undefined;

  const handleSetBasicAuth = () => {
    if (!basicUser.trim()) {
      toast.error('Enter a username for basic auth');
      return;
    }
    const encoded = encodeBasicAuthHeader(basicUser, basicPass);
    setBasicPass('');
    void onApplyBasicAuth(encoded);
  };

  return (
    <>
      <div className="flex items-center justify-between gap-2 border-b border-border-subtle py-2.5">
        <div className="flex items-center gap-2">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={disabled}
            onClick={() => setExpanded((prev) => !prev)}
            aria-expanded={expanded}
          >
            {expanded ? 'Hide authentication' : 'Authentication'}
          </Button>
          {!expanded && (headerValueStored || hasSavedHeaderName) ? (
            <span className="text-xs text-text-muted">Configured</span>
          ) : null}
        </div>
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

      {expanded ? (
        <>
          <SettingsRow label="Auth header" hint={hint} stacked>
            <div className="flex flex-wrap gap-2">
              <div className="min-w-[12rem] flex-1">
                <Input
                  type="text"
                  value={headerNameDraft}
                  onChange={(event) => onHeaderNameChange(event.target.value)}
                  placeholder="Header name (e.g. Authorization)"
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
                  placeholder={
                    headerValueStored
                      ? 'Value is set. Type to replace it'
                      : authValueStatus === 'loading' && hasSavedHeaderName
                        ? 'Checking Keychain…'
                        : authValueStatus === 'error' && hasSavedHeaderName
                          ? 'Keychain status unavailable. Type to replace'
                          : 'Bearer … or Basic …'
                  }
                  aria-label="Auth header value"
                  disabled={disabled}
                />
              </div>
            </div>
          </SettingsRow>

          <SettingsRow
            label="Basic auth"
            hint="Builds an Authorization header in Keychain. Your raw password is not stored."
            stacked
          >
            <div className="flex flex-wrap gap-2">
              <div className="min-w-[10rem] flex-1">
                <Input
                  type="text"
                  value={basicUser}
                  onChange={(event) => setBasicUser(event.target.value)}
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
                  onChange={(event) => setBasicPass(event.target.value)}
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
          </SettingsRow>
        </>
      ) : null}
    </>
  );
}
