/**
 * Settings — 6-domain shell with instant `/` search, underline sub-tabs,
 * `?tab=` deep-link support, and export/import/reset actions.
 */

import { useCallback, useMemo, useRef, useState } from 'react';

import {
  SidebarHeader,
  Tabs,
  TabsList,
  TabsTrigger,
} from '@/components/ui';
import { cn } from '@/lib/utils';

import { LlmSettingsProvider } from './AITab';
import {
  searchSettings,
  SETTINGS_DOMAINS,
  type SettingsDomainId,
  type SettingsSearchMatch,
  type SettingsTab,
} from './settingsRegistry';
import { SettingsSearchInput, SettingsSearchResults } from './SettingsSearch';
import { SettingsTransferActions } from './SettingsTransferActions';
import { useSettingsNavigation } from '../hooks/useSettingsNavigation';
import './settings.css';

export function Settings() {
  const [searchQuery, setSearchQuery] = useState('');
  const searchInputRef = useRef<HTMLInputElement | null>(null);
  const clearSearch = useCallback(() => setSearchQuery(''), []);

  const {
    activeTab,
    innerTab,
    activeDomain,
    ActiveTabComponent,
    isWideContentTab,
    mainScrollRef,
    selectTab,
    selectDomain,
  } = useSettingsNavigation(clearSearch);

  const trimmedQuery = searchQuery.trim();
  const isSearching = trimmedQuery.length > 0;
  const searchMatches = useMemo(() => searchSettings(trimmedQuery), [trimmedQuery]);

  const matchCountByDomain = useMemo(() => {
    const counts = new Map<SettingsDomainId, number>();
    for (const match of searchMatches) {
      counts.set(match.domain.id, (counts.get(match.domain.id) ?? 0) + 1);
    }
    return counts;
  }, [searchMatches]);

  const visibleDomains = useMemo(() => {
    if (!isSearching) return SETTINGS_DOMAINS;
    return SETTINGS_DOMAINS.filter((domain) => (matchCountByDomain.get(domain.id) ?? 0) > 0);
  }, [isSearching, matchCountByDomain]);

  const handleSelectMatch = (match: SettingsSearchMatch) => {
    selectTab(match.tab.id, match.item.elementId, match.item.innerTab);
  };

  const handleDomainClick = (domainId: SettingsDomainId) => {
    if (isSearching) {
      const firstInDomain = searchMatches.find((match) => match.domain.id === domainId);
      if (firstInDomain) {
        handleSelectMatch(firstInDomain);
        return;
      }
    }
    selectDomain(domainId);
  };

  return (
    <div className="settings-workspace flex h-full min-w-0 bg-bg">
      {/* Sidebar */}
      <aside className="settings-navigation flex w-[236px] shrink-0 flex-col border-r border-border-subtle bg-surface-sunken/70">
        <SidebarHeader title="Settings" />

        <SettingsSearchInput
          inputRef={searchInputRef}
          query={searchQuery}
          isSearching={isSearching}
          topMatch={searchMatches[0]}
          onQueryChange={setSearchQuery}
          onSelectMatch={handleSelectMatch}
        />

        {/* 6 minimalist domain items */}
        <nav aria-label="Settings sections" className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
          {visibleDomains.length === 0 ? (
            <p className="px-2.5 py-3 text-xs text-text-muted">
              No sections match &ldquo;{trimmedQuery}&rdquo;.
            </p>
          ) : (
            <div className="space-y-0.5">
              {visibleDomains.map((domain) => {
                const isActive = !isSearching && activeDomain.id === domain.id;
                const Icon = domain.icon;
                const matchCount = matchCountByDomain.get(domain.id);
                return (
                  <button
                    key={domain.id}
                    type="button"
                    onClick={() => handleDomainClick(domain.id)}
                    aria-current={isActive ? 'page' : undefined}
                    className={cn(
                      'group relative flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-ui transition-[background-color,box-shadow,color] duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                      isActive
                        ? 'bg-surface font-semibold text-text-primary shadow-sm ring-1 ring-border-subtle'
                        : 'text-text-secondary hover:bg-[hsl(var(--text-primary)/0.045)] hover:text-text-primary',
                    )}
                  >
                    <Icon
                      className={cn(
                        'h-4 w-4 shrink-0 transition-colors duration-fast',
                        isActive ? 'text-accent' : 'text-text-muted group-hover:text-text-secondary',
                      )}
                      strokeWidth={1.75}
                      aria-hidden="true"
                    />
                    <span className="min-w-0 flex-1 truncate">{domain.label}</span>
                    {isSearching && matchCount ? (
                      <span className="shrink-0 rounded-full bg-accent-muted px-1.5 py-0.5 text-xxs font-medium tabular-nums text-accent">
                        {matchCount}
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
          )}
        </nav>

        <SettingsTransferActions />
      </aside>

      {/* Main content — editorial reading column */}
      <main
        ref={mainScrollRef}
        className="h-full min-h-0 min-w-0 flex-1 overflow-y-auto bg-bg"
        aria-label="Settings content"
      >
        <div
          className="settings-content mx-auto w-full max-w-[1060px] px-8 pt-8 pb-16"
        >
          {isSearching ? (
            <div className="max-w-[696px]">
              <SettingsSearchResults
                query={trimmedQuery}
                matches={searchMatches}
                onClear={() => {
                  clearSearch();
                  searchInputRef.current?.focus();
                }}
                onSelectMatch={handleSelectMatch}
              />
            </div>
          ) : (
            <>
              {/* In-pane underline sub-tabs whenever a domain groups 2+ sub-sections */}
              {activeDomain.tabs.length > 1 ? (
                <div className="mb-6">
                  <Tabs
                    variant="underline"
                    value={activeTab}
                    onValueChange={(value) => selectTab(value as SettingsTab)}
                  >
                    <div className="overflow-x-auto py-1 -my-1 px-0.5 -mx-0.5">
                      <TabsList
                        aria-label={`${activeDomain.label} sections`}
                        className="flex w-max min-w-full justify-start"
                      >
                        {activeDomain.tabs.map((tab) => (
                          <TabsTrigger key={tab.id} value={tab.id}>
                            {tab.label}
                          </TabsTrigger>
                        ))}
                      </TabsList>
                    </div>
                  </Tabs>
                </div>
              ) : null}

              {/* Every pane starts at the same left edge, so the tabs hold still. */}
              <div className={cn(!isWideContentTab && 'max-w-[696px]')}>
                <LlmSettingsProvider>
                  <ActiveTabComponent innerTab={innerTab} />
                </LlmSettingsProvider>
              </div>
            </>
          )}
        </div>
      </main>
    </div>
  );
}

Settings.displayName = 'Settings';
