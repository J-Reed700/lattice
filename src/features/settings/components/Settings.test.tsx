import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, useLocation, useNavigate } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { toast } from '@/stores/toastStore';

import { Settings } from './Settings';
import {
  ALL_SETTINGS_TABS,
  getDomainForTab,
  resolveSettingsTab,
  searchSettings,
  SETTINGS_DOMAINS,
} from './settingsRegistry';

const mockSaveTextFile = vi.hoisted(() => vi.fn());
const mockOpenTextFile = vi.hoisted(() => vi.fn());
const mockExportSettings = vi.hoisted(() => vi.fn());
const mockImportSettings = vi.hoisted(() => vi.fn());
const mockResetSettings = vi.hoisted(() => vi.fn());

const JSON_FILTERS = [{ name: 'JSON', extensions: ['json'] }];

/** The error toasts besides the page's own chat-settings load, which fails at a time of its own here. */
const errorsBesidesTheSettingsLoad = () =>
  vi.mocked(toast.error).mock.calls.filter(([message]) => message !== 'Failed to load chat settings');

vi.mock('@/stores/toastStore');

vi.mock('@/lib/api', () => ({
  __esModule: true,
  VaultAPI: {
    getSettings: vi.fn().mockResolvedValue({ ok: false, error: 'not mocked' }),
    getModelDownloadPath: vi.fn().mockResolvedValue({ ok: false, error: 'not mocked' }),
    updateSettings: vi.fn().mockResolvedValue({ ok: false, error: 'not mocked' }),
    exportSettings: mockExportSettings,
    importSettings: mockImportSettings,
    resetSettings: mockResetSettings,
    saveTextFile: mockSaveTextFile,
    openTextFile: mockOpenTextFile,
  },
  default: {
    getSettings: vi.fn().mockResolvedValue({ ok: false, error: 'not mocked' }),
    getModelDownloadPath: vi.fn().mockResolvedValue({ ok: false, error: 'not mocked' }),
    updateSettings: vi.fn().mockResolvedValue({ ok: false, error: 'not mocked' }),
    exportSettings: mockExportSettings,
    importSettings: mockImportSettings,
    resetSettings: mockResetSettings,
    saveTextFile: mockSaveTextFile,
    openTextFile: mockOpenTextFile,
  },
}));

function renderSettings(initialEntries: string[] = ['/settings']) {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <MemoryRouter initialEntries={initialEntries}>
      <QueryClientProvider client={client}>{children}</QueryClientProvider>
    </MemoryRouter>
  );
  return render(<Settings />, { wrapper });
}

describe('Settings', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mockSaveTextFile.mockReset();
    mockOpenTextFile.mockReset();
    mockExportSettings.mockResolvedValue({ ok: true, data: '{"foo":"bar"}' });
    mockImportSettings.mockResolvedValue({ ok: true, data: {} });
    mockResetSettings.mockResolvedValue({ ok: true, data: {} });
  });

  it('renders the 6 balanced sidebar domains and lands on General without redundant sub-tabs', () => {
    renderSettings();

    expect(screen.getByRole('heading', { name: 'Settings' })).toBeInTheDocument();
    expect(screen.getByRole('searchbox', { name: 'Search settings' })).toBeInTheDocument();

    for (const label of [
      'General',
      'Models & AI',
      'Search & Indexing',
      'Storage & Backups',
      'Studio & Review',
      'System',
    ]) {
      expect(screen.getByRole('button', { name: label })).toBeInTheDocument();
    }

    expect(screen.getByRole('heading', { level: 1, name: 'General' })).toBeInTheDocument();
    expect(screen.queryByRole('tablist')).not.toBeInTheDocument();
  });

  it('switches between domains and underline sub-tabs when clicked', async () => {
    const user = userEvent.setup();
    renderSettings();

    await user.click(screen.getByRole('button', { name: 'Search & Indexing' }));
    expect(screen.getByRole('heading', { level: 1, name: 'Retrieval' })).toBeInTheDocument();

    await user.click(screen.getByRole('tab', { name: 'Indexing' }));
    expect(screen.getByRole('heading', { level: 1, name: 'Indexing' })).toBeInTheDocument();
  });

  it('resolves all canonical tab IDs, domain IDs, and legacy ?tab= aliases cleanly', () => {
    expect(SETTINGS_DOMAINS).toHaveLength(6);
    expect(ALL_SETTINGS_TABS).toHaveLength(16);

    for (const tab of ALL_SETTINGS_TABS) {
      const resolved = resolveSettingsTab(tab.id);
      expect(resolved).toBe(tab.id);
      const domain = getDomainForTab(resolved!);
      expect(domain.tabs.some((candidate) => candidate.id === tab.id)).toBe(true);
    }

    // Legacy and friendly aliases map deterministically
    expect(resolveSettingsTab('spaces')).toBe('display');
    expect(resolveSettingsTab('prompts')).toBe('tuning');
    expect(resolveSettingsTab('models-roles')).toBe('downloaded-models');
    expect(resolveSettingsTab('catalog')).toBe('models');
    expect(resolveSettingsTab('connections')).toBe('chat');
    expect(resolveSettingsTab('voice')).toBe('read-aloud');
    expect(resolveSettingsTab('retrieval')).toBe('search');
    expect(resolveSettingsTab('web-sources')).toBe('sources');
    // Legacy domain IDs preserve their historical default targets
    expect(resolveSettingsTab('general')).toBe('display');
    expect(resolveSettingsTab('models-ai')).toBe('models');
    expect(resolveSettingsTab('search-indexing')).toBe('search');
    expect(resolveSettingsTab('storage-sync')).toBe('vault');
    expect(resolveSettingsTab('learning-studio')).toBe('source-trust');
    expect(resolveSettingsTab('review')).toBe('code-hosts');
    expect(resolveSettingsTab('system-diagnostics')).toBe('tuning');
    // Friendly aliases for new domain/tab names
    expect(resolveSettingsTab('studio-review')).toBe('source-trust');
    expect(resolveSettingsTab('system')).toBe('privacy');
    expect(resolveSettingsTab('nonexistent')).toBeNull();
  });

  it('consumes ?tab= while keeping /settings clean so repeated /settings?tab=indexing deep-links re-activate Indexing', async () => {
    const user = userEvent.setup();
    const client = new QueryClient({
      defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
    });

    function Harness() {
      const navigate = useNavigate();
      const location = useLocation();
      return (
        <>
          <button type="button" onClick={() => navigate('/settings?tab=indexing')}>
            Jump to indexing
          </button>
          <output aria-label="settings-location">{location.pathname + location.search}</output>
          <Settings />
        </>
      );
    }

    render(
      <MemoryRouter initialEntries={['/settings?tab=indexing']}>
        <QueryClientProvider client={client}>
          <Harness />
        </QueryClientProvider>
      </MemoryRouter>,
    );

    expect(screen.getByRole('heading', { level: 1, name: 'Indexing' })).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByRole('status', { name: 'settings-location' })).toHaveTextContent('/settings'),
    );

    await user.click(screen.getByRole('button', { name: 'Storage & Backups' }));
    expect(screen.getByRole('heading', { level: 1, name: 'Vault' })).toBeInTheDocument();
    expect(screen.getByRole('status', { name: 'settings-location' })).toHaveTextContent('/settings');

    await user.click(screen.getByRole('button', { name: 'Jump to indexing' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'Indexing' })).toBeInTheDocument();
    await waitFor(() =>
      expect(screen.getByRole('status', { name: 'settings-location' })).toHaveTextContent('/settings'),
    );
  });

  describe('Instant settings search', () => {
    it('focuses search on "/" shortcut, filters domains and settings, and jumps on click', async () => {
      const user = userEvent.setup();
      renderSettings();

      const searchInput = screen.getByRole('searchbox', { name: 'Search settings' });
      expect(searchInput).not.toHaveFocus();

      await user.keyboard('/');
      expect(searchInput).toHaveFocus();

      await user.type(searchInput, 'reranker');

      expect(screen.getByRole('heading', { level: 1, name: 'Search results' })).toBeInTheDocument();
      const nav = screen.getByRole('navigation', { name: 'Settings sections' });
      expect(within(nav).getByRole('button', { name: /Search & Indexing/ })).toBeInTheDocument();
      expect(within(nav).queryByRole('button', { name: /^General$/ })).not.toBeInTheDocument();

      await user.click(screen.getByRole('button', { name: /Reranker/i }));
      expect(screen.getByRole('heading', { level: 1, name: 'Retrieval' })).toBeInTheDocument();
      expect(searchInput).toHaveValue('');
    });

    it('jumps to the top match on Enter and clears search on Escape', async () => {
      const user = userEvent.setup();
      renderSettings();

      const searchInput = screen.getByRole('searchbox', { name: 'Search settings' });
      await user.type(searchInput, 'temperature');
      expect(screen.getByRole('heading', { level: 1, name: 'Search results' })).toBeInTheDocument();

      await user.keyboard('{Escape}');
      expect(searchInput).toHaveValue('');
      expect(screen.getByRole('heading', { level: 1, name: 'General' })).toBeInTheDocument();

      await user.type(searchInput, 'telemetry{Enter}');
      expect(screen.getByRole('heading', { level: 1, name: 'Privacy' })).toBeInTheDocument();
    });

    it.each([
      ['auto-push', /Space vault sensitivity/, 'Vaults & Sensitivity'],
      ['cursor', /MCP clients, bearer tokens/, 'Clients & Grants'],
      ['jsonl', /Memory Hub audit log/, 'Activity & Storage'],
    ])('opens the Memory Hub tab that a "%s" result belongs to', async (query, result, tab) => {
      const user = userEvent.setup();
      renderSettings();

      await user.type(screen.getByRole('searchbox', { name: 'Search settings' }), query);
      await user.click(screen.getByRole('button', { name: result }));

      expect(screen.getByRole('tab', { name: tab })).toHaveAttribute('aria-selected', 'true');
    });

    it('shows a calm empty state when nothing matches', async () => {
      const user = userEvent.setup();
      renderSettings();

      const searchInput = screen.getByRole('searchbox', { name: 'Search settings' });
      await user.type(searchInput, 'xyznonexistent');

      expect(screen.getByText(/No settings match/)).toBeInTheDocument();
      expect(searchSettings('xyznonexistent')).toEqual([]);
    });

    it('finds optional code hosts settings by forge and review keywords', () => {
      expect(searchSettings('github').some((match) => match.tab.id === 'code-hosts')).toBe(true);
      expect(searchSettings('code hosts')[0]?.tab.id).toBe('code-hosts');
      expect(searchSettings('drafts').some((match) => match.tab.id === 'indexing')).toBe(true);
    });
  });

  describe('Export functionality', () => {
    it('saves the exported settings through the backend save dialog', async () => {
      const user = userEvent.setup();
      mockSaveTextFile.mockResolvedValue({ ok: true, data: true });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Export settings' }));

      await waitFor(() => {
        expect(toast.success).toHaveBeenCalledWith('Settings exported successfully', {
          duration: 3000,
        });
      });

      expect(mockExportSettings).toHaveBeenCalled();
      expect(mockSaveTextFile).toHaveBeenCalledWith(
        'lattice-settings.json',
        JSON_FILTERS,
        '{"foo":"bar"}',
      );
    });

    it('says nothing when the user cancels the save dialog', async () => {
      const user = userEvent.setup();
      mockSaveTextFile.mockResolvedValue({ ok: true, data: false });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Export settings' }));

      await waitFor(() => expect(mockSaveTextFile).toHaveBeenCalled());
      await waitFor(() =>
        expect(screen.getByRole('button', { name: 'Export settings' })).toBeEnabled(),
      );
      expect(toast.success).not.toHaveBeenCalled();
      expect(errorsBesidesTheSettingsLoad()).toEqual([]);
    });

    it('reports why the file could not be written', async () => {
      const user = userEvent.setup();
      mockSaveTextFile.mockResolvedValue({
        ok: false,
        error: 'I/O error',
        details: { code: 'FILE_SYSTEM_ERROR', message: 'I/O error', details: 'Access is denied.' },
      });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Export settings' }));

      await waitFor(() => {
        expect(toast.error).toHaveBeenCalledWith(
          "Couldn't export settings",
          expect.objectContaining({
            message: expect.stringContaining('I/O error: Access is denied.'),
            duration: 5000,
          }),
        );
      });
      expect(toast.success).not.toHaveBeenCalled();
    });

    it('does not open the save dialog when the settings cannot be exported', async () => {
      const user = userEvent.setup();
      mockExportSettings.mockResolvedValue({ ok: false, error: 'settings are locked' });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Export settings' }));

      await waitFor(() => {
        expect(toast.error).toHaveBeenCalledWith(
          "Couldn't export settings",
          expect.objectContaining({ message: expect.stringContaining('settings are locked') }),
        );
      });
      expect(mockSaveTextFile).not.toHaveBeenCalled();
    });
  });

  describe('Import functionality', () => {
    it('imports the settings file chosen in the backend open dialog', async () => {
      const user = userEvent.setup();
      mockOpenTextFile.mockResolvedValue({ ok: true, data: '{"foo":"bar"}' });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Import settings' }));

      await waitFor(() => {
        expect(mockImportSettings).toHaveBeenCalledWith('{"foo":"bar"}', false);
      });

      expect(mockOpenTextFile).toHaveBeenCalledWith(JSON_FILTERS);
      expect(toast.success).toHaveBeenCalledWith('Settings imported successfully', {
        duration: 3000,
      });
    });

    it('reports invalid settings file when backend rejects', async () => {
      const user = userEvent.setup();
      mockOpenTextFile.mockResolvedValue({ ok: true, data: 'not valid' });
      mockImportSettings.mockResolvedValue({ ok: false, error: 'parse error' });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Import settings' }));

      await waitFor(() => {
        expect(toast.error).toHaveBeenCalledWith(
          'Invalid settings file',
          expect.objectContaining({ message: 'parse error', duration: 5000 }),
        );
      });
    });

    it('imports nothing when the user cancels the open dialog', async () => {
      const user = userEvent.setup();
      mockOpenTextFile.mockResolvedValue({ ok: true, data: null });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Import settings' }));

      await waitFor(() => expect(mockOpenTextFile).toHaveBeenCalled());
      await waitFor(() =>
        expect(screen.getByRole('button', { name: 'Import settings' })).toBeEnabled(),
      );
      expect(mockImportSettings).not.toHaveBeenCalled();
      expect(toast.success).not.toHaveBeenCalled();
      expect(errorsBesidesTheSettingsLoad()).toEqual([]);
    });

    it('reports why the file could not be read and imports nothing', async () => {
      const user = userEvent.setup();
      mockOpenTextFile.mockResolvedValue({
        ok: false,
        error: 'Failed to read file: /path/to/settings.json',
        details: {
          code: 'FILE_READ_ERROR',
          message: 'Failed to read file: /path/to/settings.json',
          details: 'The file is not valid UTF-8 text.',
        },
      });

      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Import settings' }));

      await waitFor(() => {
        expect(toast.error).toHaveBeenCalledWith(
          "Couldn't import settings",
          expect.objectContaining({
            message: expect.stringContaining('The file is not valid UTF-8 text.'),
            duration: 5000,
          }),
        );
      });
      expect(mockImportSettings).not.toHaveBeenCalled();
    });
  });

  describe('Reset functionality', () => {
    it('shows confirmation dialog when reset button clicked', async () => {
      const user = userEvent.setup();
      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Reset settings' }));

      expect(screen.getByText('Reset all settings?')).toBeInTheDocument();
    });

    it('calls backend reset and reports success when confirmed', async () => {
      const user = userEvent.setup();
      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Reset settings' }));
      await user.click(screen.getByRole('button', { name: /^reset$/i }));

      await waitFor(() => {
        expect(mockResetSettings).toHaveBeenCalled();
      });
      expect(toast.success).toHaveBeenCalledWith('Settings reset to defaults', { duration: 3000 });
    });

    it('closes the reset confirmation on Escape without resetting', async () => {
      const user = userEvent.setup();
      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Reset settings' }));
      expect(screen.getByRole('dialog', { name: 'Reset all settings?' })).toBeInTheDocument();
      await user.keyboard('{Escape}');

      expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
      expect(mockResetSettings).not.toHaveBeenCalled();
    });

    it('closes dialog when cancelled and does NOT touch backend', async () => {
      const user = userEvent.setup();
      renderSettings();

      await user.click(screen.getByRole('button', { name: 'Reset settings' }));
      await user.click(screen.getByRole('button', { name: /cancel/i }));

      expect(mockResetSettings).not.toHaveBeenCalled();
      expect(screen.queryByText('Reset all settings?')).not.toBeInTheDocument();
    });
  });

  it('names the Models & AI sub-tabs honestly by their single responsibilities', () => {
    expect(ALL_SETTINGS_TABS.find((tab) => tab.id === 'downloaded-models')?.label).toBe(
      'Models & Roles',
    );
    expect(ALL_SETTINGS_TABS.find((tab) => tab.id === 'models')?.label).toBe('Catalog');
    expect(ALL_SETTINGS_TABS.find((tab) => tab.id === 'chat')?.label).toBe('Connections');
    expect(ALL_SETTINGS_TABS.find((tab) => tab.id === 'read-aloud')?.label).toBe('Voice');
  });

  it('does not announce autosave', () => {
    renderSettings();
    expect(screen.queryByText('Saved automatically')).not.toBeInTheDocument();
  });
});
