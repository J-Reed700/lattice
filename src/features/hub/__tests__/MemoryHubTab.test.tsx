import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';

import { ApiProvider } from '@/contexts/ApiContext';
import { MemoryHubTab } from '@/features/hub/components/MemoryHubTab';
import { useToastStore } from '@/stores/toastStore';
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

beforeEach(() => useToastStore.getState().dismissAll());

const toastTitles = () => useToastStore.getState().toasts.map((t) => t.title);

const auditEntry = {
  id: 7,
  at: '2026-12-20T18:30:00Z',
  clientId: 'c1',
  clientName: 'Builder',
  operation: 'search',
  outcome: 'ok',
  resultCount: 5,
  latencyMs: 14,
};

const builderClient = {
  id: 'c1', name: 'Builder', createdAt: '2026-12-20T18:30:00Z', revokedAt: null, lastSeenAt: null,
  grant: {
    readVaultsMode: 'all', readVaultIds: [], readCeiling: 'personal', includePersonalMemory: true,
    writeVaultsMode: 'all', writeVaultIds: [], capabilities: ['recall'], autoAcceptPoolMemory: false,
  },
};

function renderHubTab(overrides?: Partial<ReturnType<typeof createVaultAPIMock>>) {
  const api = Object.assign(createVaultAPIMock(), overrides);
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  // The token dialog blocks navigation, which takes a data router.
  const router = createMemoryRouter([
    { path: '/', element: <MemoryHubTab /> },
    { path: '/elsewhere', element: <p>Elsewhere</p> },
  ]);
  const utils = render(
    <QueryClientProvider client={queryClient}>
      <ApiProvider client={api as never}>
        <RouterProvider router={router} />
      </ApiProvider>
    </QueryClientProvider>,
  );
  return { ...utils, api, queryClient, router };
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
              isArchived: false,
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
        data: { entries: [auditEntry], nextCursor: null },
      }),
    });

    fireEvent.mouseDown(screen.getByRole('tab', { name: /Activity & Storage/i }));
    fireEvent.click(screen.getByRole('tab', { name: /Activity & Storage/i }));

    expect(await screen.findByText('Builder')).toBeInTheDocument();
    expect(screen.getByText('14 ms')).toBeInTheDocument();
    expect(screen.getByText(/Metadata only/i)).toBeInTheDocument();
    expect(screen.getByText('Search')).toBeInTheDocument();
    expect(screen.getByTitle(auditEntry.at)).toHaveTextContent(new Date(auditEntry.at).toLocaleString());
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

  it('asks before a change that would stop a running sync', async () => {
    const { api } = renderHubTab({
      hubGetSpokeStatus: vi.fn().mockResolvedValue({
        ok: true,
        data: { ...spokeStatus, pullSync: { ...spokeStatus.pullSync, state: 'running' } },
      }),
      hubSaveSpokeConfig: vi.fn().mockResolvedValue({ ok: true, data: spokeStatus }),
    });
    const hubUrl = await screen.findByLabelText('Hub URL');

    // The same Hub goes on syncing, so there is nothing to ask.
    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    await waitFor(() => expect(api.hubSaveSpokeConfig).toHaveBeenCalledTimes(1));

    fireEvent.change(hubUrl, { target: { value: 'https://other.example' } });
    await waitFor(() => expect(screen.getByRole('button', { name: 'Save connection' })).toBeEnabled());
    fireEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    fireEvent.click(await screen.findByRole('button', { name: /^Cancel/ }));
    await waitFor(() => expect(screen.queryByText('Stop the sync?')).not.toBeInTheDocument());

    fireEvent.click(screen.getByRole('button', { name: /Hub \/ Standalone/ }));
    expect(await screen.findByText('Stop the sync?')).toBeInTheDocument();
    expect(api.hubSaveSpokeConfig).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: /^Stop and switch/ }));
    await waitFor(() => expect(api.hubSaveSpokeConfig).toHaveBeenLastCalledWith(
      expect.objectContaining({ role: 'hub' }),
    ));
  });

  it('asks before switching to Spoke stops the running server, and then shows it off', async () => {
    const running = (await createVaultAPIMock().hubStartHost()).data;
    const asHub = (await createVaultAPIMock().hubGetSpokeStatus()).data;
    let host = running;
    let connection = asHub;
    const { api } = renderHubTab({
      hubGetHostStatus: vi.fn().mockImplementation(async () => ({ ok: true, data: host })),
      hubGetSpokeStatus: vi.fn().mockImplementation(async () => ({ ok: true, data: connection })),
      // As the backend does it: taking the Spoke role turns the in-app server off.
      hubSaveSpokeConfig: vi.fn().mockImplementation(async ({ role }: { role: string }) => {
        connection = { ...asHub, role };
        if (role === 'spoke') host = { ...running, state: 'stopped', boundAddr: null, enabled: false };
        return { ok: true, data: connection };
      }),
    });
    const server = () => screen.findByRole('switch', { name: /Run Memory Hub/ });
    expect(await server()).toHaveAttribute('aria-checked', 'true');

    fireEvent.click(screen.getByRole('button', { name: /^Spoke/ }));
    expect(await screen.findByRole('dialog', { name: 'Stop the Hub server?' }))
      .toHaveTextContent('Apps connected to it lose access.');
    fireEvent.click(screen.getByRole('button', { name: /^Cancel/ }));
    await waitFor(() => expect(screen.queryByText('Stop the Hub server?')).not.toBeInTheDocument());
    expect(api.hubSaveSpokeConfig).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole('button', { name: /^Spoke/ }));
    fireEvent.click(await screen.findByRole('button', { name: /^Stop and switch/ }));
    expect(await screen.findByLabelText('Hub URL')).toBeInTheDocument();

    const hubRole = screen.getByRole('button', { name: /Hub \/ Standalone/ });
    await waitFor(() => expect(hubRole).toBeEnabled());
    fireEvent.click(hubRole);
    expect(await server()).toHaveAttribute('aria-checked', 'false');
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
        documentCount: 4, memoryCount: 2, autoPushEnabled: false, isArchived: false,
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
    expect(await screen.findByText(/from Restricted to Personal .* grant read access to: Builder/))
      .toBeInTheDocument();
    expect(api.hubSetSpaceSensitivity).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole('button', { name: /^Confirm change/ }));
    await waitFor(() =>
      expect(api.hubSetSpaceSensitivity).toHaveBeenCalledWith('sp_health', 'personal', ['c1']),
    );
  });

  it('confirms no one when a change gives no client new access', async () => {
    const { api } = renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedVault }),
      hubPreviewSensitivityChange: vi.fn().mockResolvedValue({
        ok: true,
        data: { ...lowering, gainingRead: [] },
      }),
    });
    openTab(/Vaults/);
    await choose('Sensitivity for Health', 'Public');
    await waitFor(() =>
      expect(api.hubSetSpaceSensitivity).toHaveBeenCalledWith('sp_health', 'public', []),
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
      hubListClients: vi.fn().mockResolvedValue({ ok: true, data: [builderClient] }),
    });
    openTab(/Clients & Grants/);
    fireEvent.click(await screen.findByRole('button', { name: 'Rotate' }));
    expect(api.hubRotateClientToken).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByRole('button', { name: /^Replace token/ }));
    await waitFor(() => expect(api.hubRotateClientToken).toHaveBeenCalledWith('c1'));
    expect(await screen.findByTestId('hub-one-time-token')).toHaveTextContent('mock-rotated-token');
  });

  const revealToken = async () => {
    const { router } = renderHubTab({
      hubListClients: vi.fn().mockResolvedValue({ ok: true, data: [builderClient] }),
    });
    openTab(/Clients & Grants/);
    fireEvent.click(await screen.findByRole('button', { name: 'Rotate' }));
    fireEvent.click(await screen.findByRole('button', { name: /^Replace token/ }));
    return { router, token: await screen.findByTestId('hub-one-time-token') };
  };
  const stubClipboard = (writeText: (value: string) => Promise<void>) =>
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });

  it('does not say a token was copied when the clipboard refuses', async () => {
    stubClipboard(vi.fn().mockRejectedValue(new Error('denied')));
    await revealToken();
    const copy = screen.getByRole('button', { name: 'Copy' });
    fireEvent.click(copy);
    await waitFor(() => expect(toastTitles()).toContain('Could not copy the bearer token'));
    expect(toastTitles()).not.toContain('Copied bearer token');
    expect(copy.querySelector('.lucide-check')).toBeNull();
  });

  it('ticks the button that copied', async () => {
    stubClipboard(vi.fn().mockResolvedValue(undefined));
    await revealToken();
    const command = screen.getByRole('button', { name: 'Copy command' });
    fireEvent.click(command);
    await waitFor(() => expect(command.querySelector('.lucide-check')).not.toBeNull());
    expect(screen.getByRole('button', { name: 'Copy' }).querySelector('.lucide-check')).toBeNull();
    expect(toastTitles()).toContain('Copied Claude Code command');
  });

  it('keeps the one-time token through Esc and an outside click', async () => {
    const { token } = await revealToken();
    // Radix starts listening for outside clicks a tick after the dialog opens.
    await new Promise((resolve) => setTimeout(resolve, 0));
    fireEvent.keyDown(token, { key: 'Escape' });
    fireEvent.pointerDown(document.body);
    expect(screen.getByTestId('hub-one-time-token')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Close' })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: /saved this token/i }));
    expect(screen.queryByTestId('hub-one-time-token')).not.toBeInTheDocument();
  });

  it('does not leave the page while the one-time token is shown', async () => {
    const { router } = await revealToken();
    await act(() => router.navigate('/elsewhere'));
    expect(router.state.location.pathname).toBe('/');
    expect(screen.getByTestId('hub-one-time-token')).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: /saved this token/i }));
    await act(() => router.navigate('/elsewhere'));
    expect(await screen.findByText('Elsewhere')).toBeInTheDocument();
  });

  const grantEditor = () => screen.queryByRole('dialog', { name: /^(Add Memory Hub client|Edit grant for)/ });
  const discardQuestion = () => screen.queryByRole('dialog', { name: 'Discard what you typed?' });
  const pressEscape = () => fireEvent.keyDown(grantEditor() as HTMLElement, { key: 'Escape' });
  const openGrantEditor = async (button: string | RegExp) => {
    const utils = renderHubTab({ hubListClients: vi.fn().mockResolvedValue({ ok: true, data: [builderClient] }) });
    openTab(/Clients & Grants/);
    fireEvent.click(await screen.findByRole('button', { name: button }));
    await waitFor(() => expect(grantEditor()).toBeInTheDocument());
    return utils;
  };

  it.each([/Add client/, 'Grant'])('closes an unchanged grant editor on Escape (%s)', async (button) => {
    await openGrantEditor(button);
    pressEscape();
    expect(grantEditor()).not.toBeInTheDocument();
    expect(discardQuestion()).not.toBeInTheDocument();
  });

  it('counts a capability ticked off and on again as unchanged', async () => {
    await openGrantEditor(/Add client/);
    fireEvent.click(screen.getByRole('button', { name: /^Search/ }));
    fireEvent.click(screen.getByRole('button', { name: /^Search/ }));
    pressEscape();
    expect(grantEditor()).not.toBeInTheDocument();
  });

  it('keeps a changed grant through a click outside, and asks before discarding it', async () => {
    await openGrantEditor(/Add client/);
    // Radix starts listening for outside clicks a tick after the dialog opens.
    await act(() => new Promise<void>((resolve) => setTimeout(resolve, 0)));
    // A preset is a change, even with no name typed.
    fireEvent.click(screen.getByRole('button', { name: /^Spoke with sync/ }));
    fireEvent.pointerDown(document.body);
    expect(grantEditor()).toBeInTheDocument();
    expect(discardQuestion()).not.toBeInTheDocument();

    pressEscape();
    expect(discardQuestion()).toBeInTheDocument();
    fireEvent.click(screen.getByRole('button', { name: 'Keep editing' }));
    expect(discardQuestion()).not.toBeInTheDocument();
    expect(grantEditor()).toBeInTheDocument();

    fireEvent.click(screen.getByRole('button', { name: 'Close' }));
    fireEvent.click(screen.getByRole('button', { name: /^Discard/ }));
    await waitFor(() => expect(grantEditor()).not.toBeInTheDocument());
  });

  it('asks before leaving the page throws a changed grant away', async () => {
    const { router } = await openGrantEditor(/Add client/);
    fireEvent.change(screen.getByLabelText('Client name'), { target: { value: 'Laptop' } });

    await act(() => router.navigate('/elsewhere'));
    expect(discardQuestion()).toBeInTheDocument();
    expect(router.state.location.pathname).toBe('/');
    fireEvent.click(screen.getByRole('button', { name: 'Keep editing' }));
    expect(discardQuestion()).not.toBeInTheDocument();
    expect(screen.getByLabelText('Client name')).toHaveValue('Laptop');

    await act(() => router.navigate('/elsewhere'));
    fireEvent.click(screen.getByRole('button', { name: /^Discard/ }));
    expect(await screen.findByText('Elsewhere')).toBeInTheDocument();
  });

  it('hands the page over to the new token once the client is created', async () => {
    const { router } = await openGrantEditor(/Add client/);
    fireEvent.change(screen.getByLabelText('Client name'), { target: { value: 'Laptop' } });
    fireEvent.click(screen.getByRole('button', { name: /Create & mint token/ }));
    await screen.findByTestId('hub-one-time-token');

    await act(() => router.navigate('/elsewhere'));
    expect(router.state.location.pathname).toBe('/');
    expect(discardQuestion()).not.toBeInTheDocument();
    expect(screen.getByTestId('hub-one-time-token')).toBeInTheDocument();
  });

  it('closes a changed grant editor at once on Cancel', async () => {
    await openGrantEditor(/Add client/);
    fireEvent.change(screen.getByLabelText('Client name'), { target: { value: 'Laptop' } });
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(grantEditor()).not.toBeInTheDocument();
    expect(discardQuestion()).not.toBeInTheDocument();
  });

  const restrictedPushing = {
    ...restrictedVault,
    vaults: restrictedVault.vaults.map((vault) => ({ ...vault, autoPushEnabled: true })),
  };
  const resumes =
    'Auto-push is still on for this space: documents you add from now on are sent to the Hub.';

  it('shows auto-push off and unavailable for a Restricted space, and says why', async () => {
    renderHubTab({
      hubGetSpokeStatus: vi.fn().mockResolvedValue({ ok: true, data: spokeStatus }),
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedPushing }),
    });
    openTab(/Vaults/);
    const push = await screen.findByRole('switch', { name: 'Auto-push Health to Hub' });
    expect(push).toHaveAttribute('aria-checked', 'false');
    expect(push).toBeDisabled();
    expect(push).toHaveAccessibleDescription('Never sent: this space is Restricted');
    expect(screen.getByText(/nothing from it is sent to a Hub/)).toBeInTheDocument();
  });

  it('says sending resumes when lowering a Restricted space that still has auto-push on', async () => {
    renderHubTab({
      hubGetSpokeStatus: vi.fn().mockResolvedValue({ ok: true, data: spokeStatus }),
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedPushing }),
      hubPreviewSensitivityChange: vi.fn().mockResolvedValue({ ok: true, data: lowering }),
    });
    openTab(/Vaults/);
    await choose('Sensitivity for Health', 'Personal');
    expect(await screen.findByText(/grant read access to: Builder\. Auto-push is still on/))
      .toHaveTextContent(resumes);
  });

  it('does not speak of sending on a device that is not connected to a Hub', async () => {
    renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedPushing }),
      hubPreviewSensitivityChange: vi.fn().mockResolvedValue({ ok: true, data: lowering }),
    });
    openTab(/Vaults/);
    await choose('Sensitivity for Health', 'Personal');
    expect(await screen.findByText(/grant read access to: Builder\./)).not.toHaveTextContent('Auto-push');
  });

  it('says sending resumes when the change needs no confirming', async () => {
    renderHubTab({
      hubGetSpokeStatus: vi.fn().mockResolvedValue({ ok: true, data: spokeStatus }),
      hubListVaults: vi.fn().mockResolvedValue({ ok: true, data: restrictedPushing }),
      hubPreviewSensitivityChange: vi.fn().mockResolvedValue({
        ok: true,
        data: { ...lowering, gainingRead: [] },
      }),
    });
    openTab(/Vaults/);
    await choose('Sensitivity for Health', 'Public');
    await waitFor(() =>
      expect(useToastStore.getState().toasts.map((t) => t.message)).toContain(resumes),
    );
  });

  it('offers sync, and shows access to unfiled documents even with no spaces', async () => {
    const { api } = renderHubTab();
    openTab(/Clients & Grants/);
    fireEvent.click(await screen.findByRole('button', { name: /Add client/ }));
    expect(await screen.findByRole('combobox', { name: 'Read vaults' })).toBeInTheDocument();
    expect(screen.getByRole('combobox', { name: 'Write vaults' })).toBeInTheDocument();
    expect((await screen.findByText('Unfiled documents')).closest('li')).toHaveTextContent('Read');
    const sync = screen.getByRole('button', { name: /^Sync/ });
    expect(sync).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(screen.getByRole('button', { name: /^Spoke with sync/ }));
    expect(sync).toHaveAttribute('aria-pressed', 'true');

    fireEvent.change(screen.getByLabelText('Client name'), { target: { value: 'Laptop' } });
    fireEvent.click(screen.getByRole('button', { name: /Create & mint token/ }));
    await waitFor(() => expect(api.hubCreateClient).toHaveBeenCalledWith(expect.objectContaining({
      grant: {
        readVaultsMode: 'all', readVaultIds: [], readCeiling: 'sensitive', includePersonalMemory: true,
        writeVaultsMode: 'all', writeVaultIds: [], capabilities: ['import', 'propose', 'sync'],
        autoAcceptPoolMemory: false,
      },
    })));
  });

  it('marks archived spaces and says why unfiled documents are blocked', async () => {
    renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({
        ok: true,
        data: { ...restrictedVault, vaults: [{ ...restrictedVault.vaults[0], isArchived: true }] },
      }),
      hubPreviewClientAccess: vi.fn().mockResolvedValue({
        ok: true,
        data: {
          vaults: [{
            vaultId: 'sp_health', name: 'Health', sensitivity: 'restricted', canRead: false, canWrite: true,
            readBlockReason: 'restricted', writeBlockReason: null,
          }],
          unfiledCanRead: false,
          unfiledBlockReason: 'above_ceiling',
          defaultVaultSensitivity: 'sensitive',
        },
      }),
    });
    openTab(/Vaults/);
    expect(await screen.findByText('Archived')).toBeInTheDocument();
    openTab(/Clients & Grants/);
    fireEvent.click(await screen.findByRole('button', { name: /Add client/ }));
    expect(await screen.findByText('Health (archived)')).toBeInTheDocument();
    expect(screen.getByText('Unfiled documents').closest('li'))
      .toHaveTextContent('No read (Above read ceiling)');
  });

  it('says the spaces could not be loaded instead of offering none to pick', async () => {
    renderHubTab({
      hubListVaults: vi.fn().mockResolvedValue({ ok: false, error: 'spaces unreadable' }),
    });
    openTab(/Clients & Grants/);
    fireEvent.click(await screen.findByRole('button', { name: /Add client/ }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not load spaces: spaces unreadable');
  });

  it('says the audit log could not be loaded, and retries on request', async () => {
    const hubListAuditEntries = vi.fn().mockResolvedValue({ ok: false, error: 'database is locked' });
    renderHubTab({ hubListAuditEntries });
    openTab(/Activity & Storage/);
    expect(await screen.findByRole('alert')).toHaveTextContent('database is locked');
    expect(screen.queryByText('No matching audit entries yet.')).not.toBeInTheDocument();

    hubListAuditEntries.mockResolvedValue({ ok: true, data: { entries: [auditEntry], nextCursor: null } });
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('Builder')).toBeInTheDocument();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });

  it('keeps the loaded audit entries when older ones cannot be read', async () => {
    const hubListAuditEntries = vi.fn().mockImplementation(async (query: { cursor: string | null }) =>
      query.cursor === null
        ? { ok: true, data: { entries: [auditEntry], nextCursor: 'older' } }
        : { ok: false, error: 'database is locked' });
    renderHubTab({ hubListAuditEntries });
    openTab(/Activity & Storage/);
    fireEvent.click(await screen.findByRole('button', { name: 'Load older entries' }));
    expect(await screen.findByRole('alert')).toHaveTextContent('database is locked');
    expect(screen.getByText('Builder')).toBeInTheDocument();

    hubListAuditEntries.mockResolvedValue({
      ok: true,
      data: { entries: [{ ...auditEntry, id: 6, clientName: 'Older client' }], nextCursor: null },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('Older client')).toBeInTheDocument();
    expect(screen.getByText('Builder')).toBeInTheDocument();
  });

  it('says staged uploads could not be checked rather than showing none', async () => {
    renderHubTab({
      hubGetStagingStatus: vi.fn().mockResolvedValue({ ok: false, error: 'database is locked' }),
    });
    openTab(/Activity & Storage/);
    expect(await screen.findByText(/Staged blob uploads \(could not check\)/)).toBeInTheDocument();
    expect(screen.queryByText(/0 files/)).not.toBeInTheDocument();
  });

  it('exports with the current filter and says nothing when the save is cancelled', async () => {
    const hubExportAuditJsonl = vi.fn().mockResolvedValue({ ok: true, data: null });
    renderHubTab({ hubExportAuditJsonl });
    openTab(/Activity & Storage/);
    const button = await screen.findByRole('button', { name: /Export JSONL/ });
    fireEvent.click(button);
    await waitFor(() => expect(button).toBeEnabled());
    expect(hubExportAuditJsonl).toHaveBeenCalledWith(
      expect.objectContaining({ cursor: null, outcomeClass: 'all' }),
    );
    expect(toastTitles()).toEqual([]);
  });

  it('shows the server as it is after a failed restart', async () => {
    const running = {
      state: 'running', boundAddr: '127.0.0.1:7420', startedAt: '2026-12-20T00:00:00Z', error: null,
      enabled: true, autoStart: false, configuredBindAddr: '127.0.0.1:7420', allowHosts: [], allowOrigins: [],
      defaultVaultSensitivity: 'personal',
    };
    const hubGetHostStatus = vi.fn().mockResolvedValue({ ok: true, data: running });
    renderHubTab({
      hubGetHostStatus,
      hubSaveHostConfig: vi.fn().mockImplementation(async () => {
        hubGetHostStatus.mockResolvedValue({
          ok: true,
          data: { ...running, state: 'failed', boundAddr: null, error: 'address in use' },
        });
        return { ok: false, error: 'address in use' };
      }),
    });
    const toggle = await screen.findByRole('switch', { name: /Run Memory Hub/ });
    expect(toggle).toHaveAttribute('aria-checked', 'true');
    fireEvent.click(screen.getByRole('button', { name: 'Save host settings' }));
    await waitFor(() => expect(toggle).toHaveAttribute('aria-checked', 'false'));
  });

  it('never sends the level of unfiled documents with the server settings', async () => {
    const { api } = renderHubTab();
    fireEvent.click(await screen.findByRole('button', { name: 'Save host settings' }));
    await waitFor(() => expect(api.hubSaveHostConfig).toHaveBeenCalled());
    expect(api.hubSaveHostConfig.mock.lastCall?.[0]).not.toHaveProperty('defaultVaultSensitivity');
  });

  it('keeps unsaved connection fields through a look at another tab', async () => {
    renderHubTab({ hubGetSpokeStatus: vi.fn().mockResolvedValue({ ok: true, data: spokeStatus }) });
    fireEvent.change(await screen.findByLabelText('Hub URL'), {
      target: { value: 'https://draft.example' },
    });
    fireEvent.change(screen.getByLabelText('Spoke bearer token'), { target: { value: 'typed-token' } });
    openTab(/Vaults/);
    expect(screen.getByLabelText('Hub URL')).not.toBeVisible();
    openTab(/Connection/);
    expect(screen.getByLabelText('Hub URL')).toHaveValue('https://draft.example');
    expect(screen.getByLabelText('Spoke bearer token')).toHaveValue('typed-token');
  });

  it('refreshes what a sync brings in, once, when it stops running', async () => {
    const sync = (state: string, completedAt: string | null) => ({
      ok: true,
      data: { ...spokeStatus, pullSync: { ...spokeStatus.pullSync, state, completedAt } },
    });
    const hubGetSpokeStatus = vi.fn().mockResolvedValue(sync('running', null));
    const { queryClient } = renderHubTab({ hubGetSpokeStatus });
    expect(await screen.findByText('Syncing…')).toBeInTheDocument();
    const invalidate = vi.spyOn(queryClient, 'invalidateQueries');

    hubGetSpokeStatus.mockResolvedValue(sync('completed', '2026-12-21T10:00:00Z'));
    await queryClient.refetchQueries({ queryKey: ['hub', 'spoke'] });
    for (const queryKey of [['memory'], ['hub', 'vaults'], ['library-documents']]) {
      expect(invalidate).toHaveBeenCalledWith({ queryKey });
    }

    invalidate.mockClear();
    await queryClient.refetchQueries({ queryKey: ['hub', 'spoke'] });
    expect(invalidate).not.toHaveBeenCalled();

    // A pass that started and finished between two refreshes.
    hubGetSpokeStatus.mockResolvedValue(sync('completed', '2026-12-21T11:00:00Z'));
    await queryClient.refetchQueries({ queryKey: ['hub', 'spoke'] });
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ['memory'] });
  });

  it('clears a typed bearer token and hides the saved-token badge when the Hub URL changes', async () => {
    renderHubTab({
      hubGetSpokeStatus: vi.fn().mockResolvedValue({
        ok: true,
        data: { ...spokeStatus, hubUrl: 'https://hub-a.example', hasCredential: true },
      }),
    });
    const urlInput = await screen.findByLabelText('Hub URL');
    const tokenInput = screen.getByLabelText('Spoke bearer token');
    expect(screen.getByText('Token saved')).toBeInTheDocument();

    fireEvent.change(tokenInput, { target: { value: 'hub-a-secret' } });
    expect(tokenInput).toHaveValue('hub-a-secret');

    fireEvent.change(urlInput, { target: { value: 'https://hub-b.example' } });
    expect(tokenInput).toHaveValue('');
    expect(screen.queryByText('Token saved')).not.toBeInTheDocument();
  });
});
