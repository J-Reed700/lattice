import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeAll, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { MemoryHubTab } from '@/features/hub/components/MemoryHubTab';
import { createVaultAPIMock } from '@/tests/mocks/latticeApiMock';

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
  if (typeof globalThis.ResizeObserver === 'undefined') {
    globalThis.ResizeObserver = class ResizeObserver {
      observe() {}
      unobserve() {}
      disconnect() {}
    };
  }
});

function renderHubTab(overrides?: Partial<ReturnType<typeof createVaultAPIMock>>) {
  const api = Object.assign(createVaultAPIMock(), overrides);
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const utils = render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={api as never}>
        <MemoryHubTab />
      </ApiProvider>
    </QueryClientProvider>,
  );
  return { ...utils, api, queryClient };
}

describe('MemoryHubTab', () => {
  it('toggles in-app Memory Hub server from Connection & Mode tab', async () => {
    const { api } = renderHubTab();

    const toggle = await screen.findByRole('switch', { name: /Run Memory Hub in this app/i });
    expect(toggle).toHaveAttribute('aria-checked', 'false');

    fireEvent.click(toggle);
    await waitFor(() => {
      expect(api.hubStartHost).toHaveBeenCalledTimes(1);
    });
  });

  it('creates a client, displays live Rust policy preview, and reveals one-time token without caching it', async () => {
    const { api } = renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          defaultVaultSensitivity: 'personal',
          vaults: [
            {
              spaceId: 'sp_health',
              name: 'Health',
              icon: null,
              accentColor: null,
              sensitivity: 'restricted',
              documentCount: 4,
              memoryCount: 2,
              autoPushEnabled: false,
            },
          ],
        },
      }),
      hubPreviewClientAccess: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          vaults: [
            {
              vaultId: 'sp_health',
              name: 'Health',
              sensitivity: 'restricted',
              canRead: false,
              canWrite: true,
              readBlockReason: 'restricted',
              writeBlockReason: null,
            },
          ],
          unfiledCanRead: true,
          unfiledBlockReason: null,
          defaultVaultSensitivity: 'personal',
        },
      }),
      hubCreateClient: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          clientId: 'client_123',
          name: 'Claude Code',
          token: 'lat_one_time_secret_token_xyz',
          mcpEndpoint: 'http://127.0.0.1:7420/mcp',
        },
      }),
    });

    fireEvent.mouseDown(screen.getByRole('tab', { name: /Clients & Grants/i }));
    fireEvent.click(screen.getByRole('tab', { name: /Clients & Grants/i }));

    fireEvent.click(await screen.findByRole('button', { name: /Add client/i }));

    // Live Rust Policy access preview blocks Restricted vault
    expect(await screen.findByText(/Vault is Restricted/i)).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText('Client name'), {
      target: { value: 'Claude Code' },
    });
    fireEvent.click(screen.getByRole('button', { name: /Create & mint token/i }));

    await waitFor(() => {
      expect(api.hubCreateClient).toHaveBeenCalledWith(
        expect.objectContaining({ name: 'Claude Code' }),
      );
    });

    // One-time token modal renders token and clears it on close
    expect(await screen.findByTestId('hub-one-time-token')).toHaveTextContent(
      'lat_one_time_secret_token_xyz',
    );
    fireEvent.click(screen.getByRole('button', { name: /saved this token/i }));
    await waitFor(() => {
      expect(screen.queryByTestId('hub-one-time-token')).not.toBeInTheDocument();
    });
  });

  it('renders metadata-only audit log entries on Activity & Storage tab', async () => {
    renderHubTab({
      hubListAuditEntries: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          entries: [
            {
              id: 7,
              at: '2026-12-20T18:30:00Z',
              clientId: 'c1',
              clientName: 'Builder',
              operation: 'search',
              outcome: 'ok',
              resultCount: 5,
              latencyMs: 14,
            },
          ],
          nextCursor: null,
        },
      }),
    });

    fireEvent.mouseDown(screen.getByRole('tab', { name: /Activity & Storage/i }));
    fireEvent.click(screen.getByRole('tab', { name: /Activity & Storage/i }));

    expect(await screen.findByText('Builder')).toBeInTheDocument();
    expect(screen.getByText('14 ms')).toBeInTheDocument();
    expect(screen.getByText(/Metadata only/i)).toBeInTheDocument();
  });

  const spokeStatus = {
    role: 'spoke' as const,
    hubUrl: 'https://hub.example.com',
    hasCredential: true,
    memoryForwarding: 'off' as const,
    pullSync: {
      state: 'idle', hubUrl: null, docsComplete: false, memoriesComplete: false, disconnectOnComplete: false,
      docsSynced: 0, docsDeduped: 0, memoriesSynced: 0, memoriesDeduped: 0, lastError: null, completedAt: null,
    },
  };

  it('keeps a half-typed Hub address when the status refreshes, and saves only what was typed', async () => {
    const hubGetSpokeStatus = vi.fn().mockResolvedValue({ ok: true, data: spokeStatus });
    const { api, queryClient } = renderHubTab({
      hubGetSpokeStatus,
      hubSaveSpokeConfig: vi.fn().mockResolvedValue({ ok: true, data: spokeStatus }),
    });
    const address = await screen.findByLabelText('Hub URL');
    expect(address).toHaveValue('https://hub.example.com');
    fireEvent.change(address, { target: { value: 'https://new.example' } });

    hubGetSpokeStatus.mockResolvedValue({
      ok: true,
      data: { ...spokeStatus, pullSync: { ...spokeStatus.pullSync, docsSynced: 9 } },
    });
    await queryClient.invalidateQueries({ queryKey: ['hub', 'spoke'] });
    expect(await screen.findByText(/9 copied/)).toBeInTheDocument();
    expect(address).toHaveValue('https://new.example');

    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    await waitFor(() => expect(api.hubSaveSpokeConfig).toHaveBeenCalledWith({
      role: 'spoke', hubUrl: 'https://new.example', token: null, memoryForwarding: 'off',
    }));
  });

  it('switches roles with the saved Hub address, not one still being typed', async () => {
    const { api } = renderHubTab({
      hubGetSpokeStatus: vi.fn().mockResolvedValue({ ok: true, data: spokeStatus }),
      hubSaveSpokeConfig: vi.fn().mockResolvedValue({ ok: true, data: { ...spokeStatus, role: 'hub' } }),
    });
    fireEvent.change(await screen.findByLabelText('Hub URL'), { target: { value: 'https://unfin' } });
    fireEvent.click(screen.getByRole('button', { name: /Hub \/ Standalone/ }));
    await waitFor(() => expect(api.hubSaveSpokeConfig).toHaveBeenCalledWith({
      role: 'hub', hubUrl: 'https://hub.example.com', token: null, memoryForwarding: 'off',
    }));
  });

  it('asks before disconnecting, then copies everything first', async () => {
    const { api } = renderHubTab({
      hubGetSpokeStatus: vi.fn().mockResolvedValue({
        ok: true,
        data: { ...spokeStatus, pullSync: { ...spokeStatus.pullSync, state: 'failed', lastError: 'Hub unreachable' } },
      }),
    });
    expect(await screen.findByText('Hub unreachable')).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /Copy all & disconnect/ }));
    expect(api.hubStartPullSync).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: /^Copy and disconnect/ }));
    await waitFor(() => expect(api.hubStartPullSync).toHaveBeenCalledWith(true));
  });

  it('saves auto-start without the network settings still being typed', async () => {
    const { api } = renderHubTab();
    const bind = await screen.findByLabelText('Bind address');
    fireEvent.change(bind, { target: { value: '0.0.0.0:9' } });
    fireEvent.click(screen.getByRole('switch', { name: /Start automatically/ }));
    await waitFor(() => expect(api.hubSaveHostConfig).toHaveBeenCalledWith(
      expect.objectContaining({ autoStart: true, bindAddr: '127.0.0.1:7420' }),
    ));
    expect(bind).toHaveValue('0.0.0.0:9');

    fireEvent.change(screen.getByLabelText(/Allowed Host headers/), { target: { value: 'a.example, , b.example' } });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Save host settings' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: 'Save host settings' }));
    await waitFor(() => expect(api.hubSaveHostConfig).toHaveBeenLastCalledWith(
      expect.objectContaining({ bindAddr: '0.0.0.0:9', allowHosts: ['a.example', 'b.example'] }),
    ));
  });

  it('says so when the settings cannot be read', async () => {
    renderHubTab({ hubGetHostStatus: vi.fn().mockResolvedValue({ ok: false, error: 'database is locked' }) });
    expect(await screen.findByRole('alert')).toHaveTextContent('database is locked');
    expect(screen.queryByRole('switch', { name: /Run Memory Hub/ })).not.toBeInTheDocument();
  });

  const openTab = (name: RegExp) => {
    fireEvent.mouseDown(screen.getByRole('tab', { name }));
    fireEvent.click(screen.getByRole('tab', { name }));
  };
  const choose = async (label: string, option: string) => {
    fireEvent.keyDown(await screen.findByRole('combobox', { name: label }), { key: 'ArrowDown' });
    fireEvent.click(await screen.findByRole('option', { name: option }));
  };
  const restrictedVault = {
    defaultVaultSensitivity: 'sensitive',
    vaults: [
      {
        spaceId: 'sp_health', name: 'Health', icon: null, accentColor: null, sensitivity: 'restricted',
        documentCount: 4, memoryCount: 2, autoPushEnabled: false,
      },
    ],
  };
  const lowering = {
    spaceId: 'sp_health', currentSensitivity: 'restricted', nextSensitivity: 'personal',
    gainingRead: [{ id: 'c1', name: 'Builder' }], losingRead: [],
  };

  it('names the clients that gain access before lowering a space, and changes nothing until confirmed', async () => {
    const { api } = renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedVault }),
      hubPreviewSensitivityChange: vi.fn().mockResolvedValue({ ok: true, data: lowering }),
      hubSetSpaceSensitivity: vi.fn().mockResolvedValue({ ok: true, data: lowering }),
    });
    openTab(/Vaults/);
    await choose('Sensitivity for Health', 'Personal');
    expect(await screen.findByText(/grant read access to: Builder/)).toBeInTheDocument();
    expect(api.hubSetSpaceSensitivity).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /^Confirm change/ }));
    await waitFor(() =>
      expect(api.hubSetSpaceSensitivity).toHaveBeenCalledWith('sp_health', 'personal'),
    );
  });

  it('leaves the sensitivity alone when it cannot tell who would gain access', async () => {
    const { api } = renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedVault }),
      hubPreviewSensitivityChange: vi.fn().mockResolvedValue({ ok: false, error: 'database is locked' }),
    });
    openTab(/Vaults/);
    const level = await screen.findByRole('combobox', { name: 'Sensitivity for Health' });
    await choose('Sensitivity for Health', 'Public');
    await waitFor(() => expect(api.hubPreviewSensitivityChange).toHaveBeenCalled());
    await waitFor(() => expect(level).toBeEnabled());
    expect(api.hubSetSpaceSensitivity).not.toHaveBeenCalled();
  });

  it('asks before changing the level of unfiled documents', async () => {
    const { api } = renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedVault }),
    });
    openTab(/Vaults/);
    await waitFor(() =>
      expect(screen.getByRole('combobox', { name: 'Default vault sensitivity' })).toBeEnabled(),
    );
    await choose('Default vault sensitivity', 'Public');
    expect(await screen.findByText(/will count as Public/)).toBeInTheDocument();
    expect(api.hubSetDefaultVaultSensitivity).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /^Change level/ }));
    await waitFor(() => expect(api.hubSetDefaultVaultSensitivity).toHaveBeenCalledWith('public'));
  });

  it('never passes off a failed load as having no clients or spaces', async () => {
    renderHubTab({
      hubListClients: vi.fn().mockResolvedValue({ ok: false, error: 'clients unreadable' }),
      hubListVaults: vi.fn().mockResolvedValue({ ok: false, error: 'spaces unreadable' }),
    });
    openTab(/Clients & Grants/);
    expect(await screen.findByText(/clients unreadable/)).toBeInTheDocument();
    expect(screen.queryByText('No active clients')).not.toBeInTheDocument();
    openTab(/Vaults/);
    expect(await screen.findByText(/spaces unreadable/)).toBeInTheDocument();
    expect(screen.queryByText('No spaces found.')).not.toBeInTheDocument();
  });

  it('warns that a new token cuts the client off before replacing it', async () => {
    const { api } = renderHubTab({
      hubListClients: vi.fn().mockResolvedValue({
        ok: true,
        data: [{
          id: 'c1', name: 'Builder', createdAt: '2026-12-20T18:30:00Z', revokedAt: null, lastSeenAt: null,
          grant: {
            readVaultsMode: 'all', readVaultIds: [], readCeiling: 'personal', includePersonalMemory: true,
            writeVaultsMode: 'all', writeVaultIds: [], capabilities: ['recall'], autoAcceptPoolMemory: false,
          },
        }],
      }),
    });
    openTab(/Clients & Grants/);
    fireEvent.click(await screen.findByRole('button', { name: 'Rotate' }));
    expect(api.hubRotateClientToken).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: /^Replace token/ }));
    await waitFor(() => expect(api.hubRotateClientToken).toHaveBeenCalledWith('c1'));
    expect(await screen.findByTestId('hub-one-time-token')).toHaveTextContent('mock-rotated-token');
  });
});
