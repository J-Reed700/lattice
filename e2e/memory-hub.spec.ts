import { expect, type Page } from '@playwright/test';
import type { HubClientDto, HubCreateClientRequestDto, HubGrantDto } from '../src/lib/bindings';
import { argsOf, installShell, journeyTest, STAMP, type ShellBackend } from './fixtures/shell';
import { serveCommands } from './fixtures/tauri';

interface HubBackend extends ShellBackend {
  state: { clients: HubClientDto[]; sensitivity: string; auditError: string | null };
}

const CLAUDE_CODE = { id: 'client_code', name: 'Claude Code' };

/** One restricted space and no clients, held in Node like the Hub's control tables. */
async function installHubFixture(page: Page): Promise<HubBackend> {
  const shell = await installShell(page);
  const state: HubBackend['state'] = { clients: [], sensitivity: 'restricted', auditError: null };
  const impact = () => ({
    spaceId: 'space_health',
    currentSensitivity: state.sensitivity,
    nextSensitivity: 'personal',
    gainingRead: [CLAUDE_CODE],
    losingRead: [],
  });

  await serveCommands(page, () => ({
    hub_list_clients: () => state.clients,
    hub_create_client: (args) => {
      const request = args.request as HubCreateClientRequestDto;
      state.clients.push({
        id: 'client_new', name: request.name, createdAt: STAMP, revokedAt: null, lastSeenAt: null,
        grant: request.grant as HubGrantDto,
      });
      return {
        clientId: 'client_new', name: request.name, token: 'lat_e2e_one_time_token',
        mcpEndpoint: 'http://127.0.0.1:7420/mcp',
      };
    },
    hub_preview_client_access: () => ({
      vaults: [], unfiledCanRead: true, unfiledBlockReason: null, defaultVaultSensitivity: 'personal',
    }),
    hub_list_vaults: () => ({
      defaultVaultSensitivity: 'personal',
      vaults: [{
        spaceId: 'space_health', name: 'Health', icon: null, accentColor: null, sensitivity: state.sensitivity,
        documentCount: 4, memoryCount: 2, autoPushEnabled: false, isArchived: false,
      }],
    }),
    hub_preview_sensitivity_change: () => impact(),
    hub_set_space_sensitivity: (args) => {
      const applied = impact();
      state.sensitivity = String(args.sensitivity);
      return applied;
    },
    hub_list_audit_entries: () => {
      if (state.auditError) throw new Error(state.auditError);
      return {
        entries: [{
          id: 1, at: STAMP, clientId: CLAUDE_CODE.id, clientName: CLAUDE_CODE.name, operation: 'recall',
          outcome: 'ok', resultCount: 2, latencyMs: 12,
        }],
        nextCursor: null,
      };
    },
  }));

  return { ...shell, state };
}

const test = journeyTest(installHubFixture);

async function openHub(page: Page, tab: string) {
  await page.goto('/settings?tab=memory-hub');
  await page.getByRole('tab', { name: tab, exact: true }).click();
}

test('a new client\'s one-time token stays on screen until it is saved', async ({ page, backend }) => {
  await openHub(page, 'Clients & Grants');
  await page.getByRole('button', { name: 'Add client' }).click();
  const editor = page.getByRole('dialog', { name: 'Add Memory Hub client' });
  await editor.getByLabel('Client name').fill('Laptop');
  await expect(editor.getByText('Unfiled documents')).toBeVisible();
  await editor.getByRole('button', { name: 'Create & mint token' }).click();

  const reveal = page.getByRole('dialog', { name: 'Save bearer token for Laptop' });
  await expect(reveal.getByTestId('hub-one-time-token')).toHaveText('lat_e2e_one_time_token');
  await page.keyboard.press('Escape');
  await page.mouse.click(5, 5);
  await expect(reveal).toBeVisible();
  await expect(reveal.getByRole('button', { name: 'Close', exact: true })).toHaveCount(0);
  await reveal.getByRole('button', { name: /saved this token/ }).click();
  await expect(reveal).toBeHidden();

  await expect(page.getByTestId('hub-client-row')).toContainText('Laptop');
  await expect(page.getByTestId('hub-client-row')).toContainText('Reads ≤ Personal');
  expect(argsOf(backend, 'hub_create_client')).toHaveLength(1);
});

test('lowering a space names who gains access and confirms exactly them', async ({ page, backend }) => {
  await openHub(page, 'Vaults & Sensitivity');
  const level = page.getByRole('combobox', { name: 'Sensitivity for Health' });
  await level.click();
  await page.getByRole('option', { name: 'Personal', exact: true }).click();

  const confirm = page.getByRole('dialog', { name: /Lower sensitivity of/ });
  await expect(confirm).toContainText('Changing from Restricted to Personal will immediately grant read access to: Claude Code.');
  expect(argsOf(backend, 'hub_set_space_sensitivity')).toEqual([]);
  await confirm.getByRole('button', { name: /^Confirm change/ }).click();

  await expect(level).toContainText('Personal');
  expect(argsOf(backend, 'hub_set_space_sensitivity')).toEqual([
    { spaceId: 'space_health', sensitivity: 'personal', confirmedGainingClientIds: ['client_code'] },
  ]);
});

test('an audit log that cannot be read says so and can be retried', async ({ page, backend }) => {
  backend.state.auditError = 'database is locked';
  await openHub(page, 'Activity & Storage');
  const alert = page.getByRole('alert').filter({ hasText: 'Could not load the audit log' });
  // The app retries a failed read three times, backing off 1s, 2s and 4s, before showing it.
  await expect(alert).toContainText('database is locked', { timeout: 20_000 });
  await expect(page.getByText('No matching audit entries yet.')).toHaveCount(0);

  backend.state.auditError = null;
  await alert.getByRole('button', { name: 'Retry' }).click();
  await expect(page.getByRole('cell', { name: 'Recall memories' })).toBeVisible();
});
