/**
 * Display settings.
 *
 * Theme is read and written through the backend `ui.theme` slice (React
 * Query is the mirror; the Rust SettingsRepository is the SSOT) because
 * `useApplyTheme` applies it from there. Whether Iris shows is a UI-only
 * preference, kept in her store.
 */

import { useMemo } from 'react';

import { Check, Monitor, Moon, RefreshCw, Sun } from 'lucide-react';

import { Button, PageHeader, SettingsRow, SettingsSection, Switch } from '@/components/ui';
import { useIrisStore } from '@/features/iris/stores/irisStore';
import { cn } from '@/lib/utils';
import type { PaletteCommand } from '@/shared/commands/paletteCommandsStore';
import { useRegisterPaletteCommands } from '@/shared/commands/useRegisterPaletteCommands';
import { useSettingsQuery, useUpdateSettingsMutation } from '@/shared/settings/useSettingsQuery';
import { openExternalUrl } from '@/utils/openExternalUrl';

import { SWITCH_CLASS } from './settingsStyles';
import {
  useCheckForUpdatesMutation,
  useVersionInfoQuery,
} from '../hooks/useUpdateCheckQuery';

const THEMES = [
  { value: 'light', label: 'Light', icon: Sun },
  { value: 'dark', label: 'Dark', icon: Moon },
  { value: 'system', label: 'System', icon: Monitor },
] as const;

export function DisplayTab() {
  const { data: settings, isLoading, isError, refetch } = useSettingsQuery();
  const updateSettings = useUpdateSettingsMutation();
  const activeTheme = settings?.ui.theme ?? 'system';
  const irisEnabled = useIrisStore((state) => state.enabled);
  const setIrisEnabled = useIrisStore((state) => state.setEnabled);

  const { data: versionInfo } = useVersionInfoQuery();
  const checkForUpdates = useCheckForUpdatesMutation();
  const checkMutate = checkForUpdates.mutate;
  const isChecking = checkForUpdates.isPending;
  const update = checkForUpdates.data;

  const paletteCommands = useMemo<PaletteCommand[]>(
    () => [
      {
        id: 'app.checkUpdates',
        label: 'Check for updates',
        group: 'General',
        icon: RefreshCw,
        enabled: !isChecking,
        run: () => checkMutate(),
      },
    ],
    [isChecking, checkMutate],
  );
  useRegisterPaletteCommands(paletteCommands);

  const updateHint = isChecking
    ? 'Checking…'
    : checkForUpdates.isError
      ? "Couldn't check for updates. Try again in a minute."
      : update
        ? update.available && update.latestVersion
          ? `Version ${update.latestVersion} is available.`
          : 'Up to date.'
        : undefined;

  return (
    <>
      <PageHeader
        title="General"
        description="Appearance, sidebar activity indicator, and application updates."
      />

      <SettingsSection title="Appearance">
        <SettingsRow label="Theme" hint="Choose a look, or follow your system appearance." stacked>
          <div role="radiogroup" aria-label="Theme" className="grid w-full grid-cols-3 gap-3">
            {THEMES.map((theme) => {
              const isActive = activeTheme === theme.value;
              const Icon = theme.icon;
              return (
                <button
                  key={theme.value}
                  type="button"
                  role="radio"
                  aria-checked={isActive}
                  tabIndex={isActive ? 0 : -1}
                  onKeyDown={(event) => {
                    const direction = ['ArrowRight', 'ArrowDown'].includes(event.key)
                      ? 1
                      : ['ArrowLeft', 'ArrowUp'].includes(event.key)
                        ? -1
                        : 0;
                    if (!direction) return;
                    event.preventDefault();
                    const index = THEMES.findIndex((item) => item.value === theme.value);
                    const next = THEMES[(index + direction + THEMES.length) % THEMES.length];
                    const buttons =
                      event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>(
                        '[role="radio"]',
                      );
                    buttons?.[(index + direction + THEMES.length) % THEMES.length]?.focus();
                    updateSettings.mutate({ category: 'ui', updates: { theme: next.value } });
                  }}
                  disabled={isLoading || !settings || updateSettings.isPending}
                  onClick={() =>
                    updateSettings.mutate({ category: 'ui', updates: { theme: theme.value } })
                  }
                  className={cn(
                    'min-w-0 rounded-xl border p-2.5 text-sm shadow-sm transition-[border-color,background-color,box-shadow,color] duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-50',
                    isActive
                      ? 'border-accent bg-surface text-accent ring-1 ring-accent/25'
                      : 'border-border-subtle bg-surface text-text-secondary hover:border-border-default hover:text-text-primary',
                  )}
                >
                  <span className="theme-preview" data-preview={theme.value} aria-hidden="true">
                    {(theme.value === 'system'
                      ? (['light', 'dark'] as const)
                      : [theme.value]
                    ).map((scene) => {
                      const isDark = scene === 'dark';
                      return (
                        <span
                          key={scene}
                          className="theme-preview-scene"
                          data-scene={scene}
                          style={{ backgroundColor: isDark ? '#1c1917' : '#faf7f2' }}
                        >
                          <span
                            className="theme-preview-sidebar"
                            style={{ backgroundColor: isDark ? '#141210' : '#efeae2' }}
                          >
                            <span
                              style={{ backgroundColor: isDark ? '#24211e' : '#ffffff' }}
                            />
                            <span />
                            <span />
                          </span>
                          <span className="theme-preview-page">
                            <span
                              className="theme-preview-card"
                              style={{ backgroundColor: isDark ? '#24211e' : '#ffffff' }}
                            >
                              <span
                                style={{ backgroundColor: isDark ? '#d98c6c' : '#9b4431' }}
                              />
                              <span />
                              <span />
                            </span>
                          </span>
                        </span>
                      );
                    })}
                  </span>
                  <span className="mt-2 flex flex-wrap items-center justify-center gap-1.5 py-1 text-xs font-medium">
                    <Icon className="h-3.5 w-3.5" aria-hidden="true" />
                    {theme.label}
                    {isActive ? <Check className="h-3 w-3" aria-hidden="true" /> : null}
                  </span>
                </button>
              );
            })}
          </div>
        </SettingsRow>
        {isError && (
          <p role="alert" className="py-2 text-sm text-danger-fg">
            Couldn&apos;t load your appearance settings.{' '}
            <button type="button" className="underline" onClick={() => void refetch()}>
              Try again
            </button>
          </p>
        )}
        {updateSettings.isError && (
          <p role="alert" className="py-2 text-sm text-danger-fg">
            Couldn&apos;t save your theme. Try selecting it again.
          </p>
        )}
        <SettingsRow
          label="Iris"
          hint="Sidebar indicator for background activity."
          htmlFor="display-iris"
        >
          <Switch
            id="display-iris"
            className={SWITCH_CLASS}
            checked={irisEnabled}
            onCheckedChange={setIrisEnabled}
          />
        </SettingsRow>
      </SettingsSection>

      <SettingsSection title="About">
        <SettingsRow
          label="Version"
          hint={versionInfo?.commitHash ? `Build ${versionInfo.commitHash}` : undefined}
        >
          <span className="text-sm tabular-nums text-text-primary">
            {versionInfo?.version ?? '—'}
          </span>
        </SettingsRow>
        <SettingsRow label="Updates" hint={updateHint}>
          <div className="flex items-center gap-3">
            {update?.available && update.downloadUrl && /^https?:\/\//i.test(update.downloadUrl) ? (
              <a
                href={update.downloadUrl}
                target="_blank"
                rel="noopener noreferrer"
                className="text-sm text-accent hover:underline"
                onClick={(e) => {
                  e.preventDefault();
                  void openExternalUrl(update.downloadUrl!);
                }}
                onAuxClick={(e) => {
                  if (e.button === 1) {
                    e.preventDefault();
                    void openExternalUrl(update.downloadUrl!);
                  }
                }}
              >
                Download
              </a>
            ) : null}
            <Button
              type="button"
              variant="outline"
              onClick={() => checkMutate()}
              disabled={isChecking}
            >
              {isChecking ? 'Checking…' : 'Check for updates'}
            </Button>
          </div>
        </SettingsRow>
      </SettingsSection>
    </>
  );
}
