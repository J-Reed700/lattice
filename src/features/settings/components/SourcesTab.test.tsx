import type { ReactNode } from 'react';

import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { VaultAPI } from '@/lib/api';
import type {
  FinderStatusDto,
  KeyServiceDto,
  KeyStatusDto,
  SourcesStatusDto,
} from '@/lib/bindings';
import { makeAppSettings } from '@/tests/fixtures/appSettings';

import { SourcesTab } from './SourcesTab';

const SECRET = 'BSA-test-key-0f3c9a7e';

const healthy = {
  state: 'healthy',
  until: null,
  lastError: null,
  calls: 0,
  answered: 0,
  empty: 0,
  failed: 0,
  skipped: 0,
  medianMs: null,
} as const;

function finder(overrides: Partial<FinderStatusDto> & Pick<FinderStatusDto, 'id' | 'name'>): FinderStatusDto {
  return {
    reach: 'openWeb',
    needs: { kind: 'nothing' },
    disclosure: `Your query is sent to ${overrides.name}, which may log it`,
    enabled: true,
    gate: null,
    health: { ...healthy },
    ...overrides,
  };
}

const KEY_NAMES: Record<KeyServiceDto, string> = {
  brave: 'Brave Search',
  tavily: 'Tavily',
  exa: 'Exa',
  github: 'GitHub',
  semanticScholar: 'Semantic Scholar',
  apiDataGov: 'api.data.gov',
  stackExchange: 'Stack Exchange',
  openAlex: 'OpenAlex',
  marginalia: 'Marginalia',
  crossrefPlus: 'Crossref Metadata Plus',
};

function keys(stored: KeyServiceDto[] = []): KeyStatusDto[] {
  return (Object.keys(KEY_NAMES) as KeyServiceDto[]).map((service) => ({
    service,
    name: KEY_NAMES[service],
    keyPageUrl: `https://example.org/${service}`,
    stored: stored.includes(service),
  }));
}

function status(storedKeys: KeyServiceDto[] = []): SourcesStatusDto {
  const braveStored = storedKeys.includes('brave');
  return {
    finders: [
      finder({ id: 'duckduckgo', name: 'DuckDuckGo' }),
      finder({
        id: 'brave',
        name: 'Brave Search',
        needs: { kind: 'requiredKey', service: 'brave' },
        disclosure: 'Your query is sent to brave.com under your key',
        gate: braveStored ? null : 'noKey',
      }),
      finder({
        id: 'searxng',
        name: 'SearXNG',
        needs: { kind: 'instanceUrl' },
        disclosure: 'Your query is sent to the instance you set; its operator may log it',
        gate: 'noInstance',
      }),
      finder({
        id: 'github',
        name: 'GitHub',
        reach: 'codeHost',
        needs: { kind: 'optionalKey', service: 'github' },
      }),
      finder({
        id: 'openalex',
        name: 'OpenAlex',
        reach: 'scholarly',
        needs: { kind: 'optionalKey', service: 'openAlex' },
      }),
      finder({
        id: 'crossref',
        name: 'Crossref',
        reach: 'scholarly',
        needs: { kind: 'optionalKey', service: 'crossrefPlus' },
      }),
      finder({
        id: 'marginalia',
        name: 'Marginalia',
        needs: { kind: 'optionalKey', service: 'marginalia' },
      }),
      finder({ id: 'wayback_cdx', name: 'Internet Archive (CDX)', reach: 'archive' }),
    ],
    keys: keys(storedKeys),
  };
}

function renderSourcesTab() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return render(<SourcesTab />, { wrapper });
}

describe('SourcesTab', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(VaultAPI.getSettings).mockResolvedValue({ ok: true, data: makeAppSettings() });
    vi.mocked(VaultAPI.updateSettings).mockResolvedValue({ ok: true, data: makeAppSettings() });
    vi.mocked(VaultAPI.getSourcesStatus).mockResolvedValue({ ok: true, data: status() });
    vi.mocked(VaultAPI.checkSourcingAddress).mockResolvedValue({ ok: true, data: true });
  });

  it('lists finders by group with their privacy line, web page reading toggle, and why they are off', async () => {
    const user = userEvent.setup();
    renderSourcesTab();

    expect(await screen.findByRole('heading', { level: 1, name: 'Web Sources' })).toBeInTheDocument();
    expect(await screen.findByText('Your query is sent to brave.com under your key.')).toBeInTheDocument();
    expect(screen.getByTestId('status-brave')).toHaveTextContent('Needs your Brave Search key');
    expect(screen.getByTestId('status-searxng')).toHaveTextContent('Needs your SearXNG address');
    expect(screen.getByTestId('status-duckduckgo')).toHaveTextContent('Ready');
    expect(screen.getByRole('heading', { name: 'Code hosts' })).toBeInTheDocument();
    expect(screen.getByRole('heading', { name: 'Internet Archive' })).toBeInTheDocument();
    expect(screen.getByLabelText('Read pages from the Internet Archive')).toBeChecked();

    const readWebPages = screen.getByLabelText('Read web pages');
    expect(readWebPages).toBeChecked();
    await user.click(readWebPages);
    await waitFor(() =>
      expect(VaultAPI.updateSettings).toHaveBeenCalledWith(
        expect.objectContaining({
          category: 'search',
          updates: expect.objectContaining({
            retrievalTuning: expect.objectContaining({ readWebPages: false }),
          }),
        }),
      ),
    );
  });

  it('saves a key and shows that one is saved, never the key', async () => {
    const user = userEvent.setup();
    vi.mocked(VaultAPI.saveSourceKey).mockResolvedValue({ ok: true, data: status(['brave']) });
    const { container } = renderSourcesTab();

    const field = await screen.findByLabelText('Brave Search key');
    await user.type(field, SECRET);
    const row = field.closest('.settings-row') as HTMLElement;
    await user.click(within(row).getByRole('button', { name: 'Save' }));

    await waitFor(() => expect(VaultAPI.saveSourceKey).toHaveBeenCalledWith('brave', SECRET));
    expect(await within(row).findByText('Key saved')).toBeInTheDocument();
    expect(screen.getByLabelText('Brave Search key')).toHaveValue('');
    expect(container.innerHTML).not.toContain(SECRET);
    await waitFor(() => expect(screen.getByTestId('status-brave')).toHaveTextContent('Ready'));
  });

  it('offers a key field for OpenAlex, Marginalia and Crossref Metadata Plus', async () => {
    const user = userEvent.setup();
    vi.mocked(VaultAPI.saveSourceKey).mockResolvedValue({ ok: true, data: status(['openAlex']) });
    renderSourcesTab();

    expect(await screen.findByLabelText('Marginalia key')).toBeInTheDocument();
    expect(screen.getByLabelText('Crossref Metadata Plus key')).toBeInTheDocument();
    expect(screen.getByText('OpenAlex works without it; a key raises its limits.')).toBeInTheDocument();
    expect(screen.getByText('Marginalia works without it; a key raises its limits.')).toBeInTheDocument();

    await user.type(screen.getByLabelText('OpenAlex key'), SECRET);
    const row = screen.getByLabelText('OpenAlex key').closest('.settings-row') as HTMLElement;
    await user.click(within(row).getByRole('button', { name: 'Save' }));
    await waitFor(() => expect(VaultAPI.saveSourceKey).toHaveBeenCalledWith('openAlex', SECRET));
  });

  it('removes a saved key', async () => {
    const user = userEvent.setup();
    vi.mocked(VaultAPI.getSourcesStatus).mockResolvedValue({ ok: true, data: status(['brave']) });
    vi.mocked(VaultAPI.removeSourceKey).mockResolvedValue({ ok: true, data: status() });
    renderSourcesTab();

    const row = (await screen.findByLabelText('Brave Search key')).closest('.settings-row') as HTMLElement;
    expect(within(row).getByText('Key saved')).toBeInTheDocument();
    await user.click(within(row).getByRole('button', { name: 'Remove' }));

    await waitFor(() => expect(VaultAPI.removeSourceKey).toHaveBeenCalledWith('brave'));
    await waitFor(() => expect(within(row).queryByText('Key saved')).not.toBeInTheDocument());
    expect(screen.getByTestId('status-brave')).toHaveTextContent('Needs your Brave Search key');
  });

  it('turns a finder off through the sourcing settings', async () => {
    const user = userEvent.setup();
    renderSourcesTab();

    await user.click(await screen.findByLabelText('Use DuckDuckGo'));

    await waitFor(() =>
      expect(VaultAPI.updateSettings).toHaveBeenCalledWith({
        category: 'sourcing',
        updates: { finders: { duckduckgo: { enabled: false } } },
      })
    );
    await waitFor(() => expect(VaultAPI.getSourcesStatus).toHaveBeenCalledTimes(2));
  });

  it('checks the SearXNG address with the backend before saving it', async () => {
    vi.mocked(VaultAPI.checkSourcingAddress).mockImplementation(async (_field, value) => ({
      ok: true,
      data: value === 'https://search.example.org',
    }));
    const user = userEvent.setup();
    renderSourcesTab();

    const field = await screen.findByLabelText('Server address');
    const save = within(field.closest('.settings-row') as HTMLElement).getByRole('button', { name: /save|clear/i });
    await user.type(field, 'search.example.org');
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Enter an address that starts with http:// or https://'
    );
    expect(VaultAPI.checkSourcingAddress).toHaveBeenCalledWith('searxngUrl', 'search.example.org');
    expect(save).toBeDisabled();

    await user.clear(field);
    await user.type(field, 'https://search.example.org');
    await waitFor(() => expect(save).toBeEnabled());
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    await user.click(save);

    await waitFor(() =>
      expect(VaultAPI.updateSettings).toHaveBeenCalledWith({
        category: 'sourcing',
        updates: { searxngUrl: 'https://search.example.org' },
      })
    );
  });

  it('takes the backend’s answer on a contact', async () => {
    vi.mocked(VaultAPI.checkSourcingAddress).mockImplementation(async (_field, value) => ({
      ok: true,
      data: value === 'https://mastodon.social/@x',
    }));
    const user = userEvent.setup();
    renderSourcesTab();

    const field = await screen.findByLabelText('Your email or web address');
    const save = within(field.closest('.settings-row') as HTMLElement).getByRole('button', { name: /save|clear/i });
    await user.type(field, 'a/b@x.org');
    expect(await screen.findByRole('alert')).toHaveTextContent(
      'Enter an email address, or a web address that starts with http:// or https://'
    );
    expect(VaultAPI.checkSourcingAddress).toHaveBeenCalledWith('contact', 'a/b@x.org');
    expect(save).toBeDisabled();

    await user.clear(field);
    await user.type(field, 'https://mastodon.social/@x');
    await waitFor(() => expect(save).toBeEnabled());
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
    await user.click(save);

    await waitFor(() =>
      expect(VaultAPI.updateSettings).toHaveBeenCalledWith({
        category: 'sourcing',
        updates: { contact: 'https://mastodon.social/@x' },
      })
    );
  });

  it('keeps Save off until the backend has answered', async () => {
    let answer: (accepted: boolean) => void = () => {};
    vi.mocked(VaultAPI.checkSourcingAddress).mockImplementation(
      () =>
        new Promise((resolve) => {
          answer = (accepted) => resolve({ ok: true, data: accepted });
        })
    );
    const user = userEvent.setup();
    renderSourcesTab();

    const field = await screen.findByLabelText('Server address');
    const save = within(field.closest('.settings-row') as HTMLElement).getByRole('button', { name: /save|clear/i });
    await user.click(field);
    await user.paste('https://search.example.org');
    await waitFor(() =>
      expect(VaultAPI.checkSourcingAddress).toHaveBeenCalledWith('searxngUrl', 'https://search.example.org')
    );
    expect(save).toBeDisabled();
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();

    await act(async () => answer(true));
    await waitFor(() => expect(save).toBeEnabled());
  });
});
