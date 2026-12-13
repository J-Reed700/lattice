import { describe, expect, it } from 'vitest';

import {
  ALL_SETTINGS_TABS,
  resolveSettingsTab,
  SEARCHABLE_SETTINGS,
  searchSettings,
} from './settingsRegistry';

describe('settingsRegistry', () => {
  it('includes at least one searchable setting for every registered tab', () => {
    const indexedTabs = new Set(SEARCHABLE_SETTINGS.map((entry) => entry.tabId));
    for (const tab of ALL_SETTINGS_TABS) {
      expect(indexedTabs.has(tab.id), `Missing SEARCHABLE_SETTINGS entry for tab "${tab.id}"`).toBe(
        true,
      );
    }
  });

  it('finds the code-hosts tab via settings search and deep-link resolution', () => {
    expect(resolveSettingsTab('code-hosts')).toBe('code-hosts');
    expect(resolveSettingsTab('review')).toBe('code-hosts');

    for (const query of ['code hosts', 'github', 'gitlab', 'pull request']) {
      const matches = searchSettings(query);
      expect(
        matches.some((match) => match.tab.id === 'code-hosts'),
        `Expected "${query}" to match code-hosts`,
      ).toBe(true);
    }
  });
});
