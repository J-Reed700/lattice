import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import '@/tests/interactionDom';

import { hostFixture, userFixture } from './forgeFixtures';
import { failed, ok } from '../../../__tests__/fixtures';
import { ForgeHostsSettings } from '../ForgeHostsSettings';

type Api = Parameters<typeof renderWithApi>[1];

function settings(api: Api = {}, hosts = [hostFixture()]) {
  const gitReviewForgeHosts = vi.fn().mockResolvedValue(ok(hosts));
  const view = renderWithApi(<ForgeHostsSettings />, { gitReviewForgeHosts, ...api });
  return { ...view, gitReviewForgeHosts, user: userEvent.setup() };
}

const row = (host: string) => screen.getByText(host, { selector: 'p' }).closest('li') as HTMLElement;
const toasts = () => useToastStore.getState().toasts;

beforeEach(() => {
  useToastStore.setState({ toasts: [] });
});

describe('the list', () => {
  it('shows each host with who its token is for and when it was last checked', async () => {
    settings();
    await screen.findByText('git.example.com', { selector: 'p' });
    const mine = row('git.example.com');
    expect(within(mine).getByText(/Signed in as @alice · checked /)).toBeInTheDocument();
    expect(within(mine).getByText('GitLab')).toBeInTheDocument();
    expect(within(mine).getByRole('button', { name: 'Test' })).toBeInTheDocument();
    expect(within(mine).getByRole('button', { name: 'Replace token' })).toBeInTheDocument();
  });

  it('lists the two common hosts ready to connect, until they are added', async () => {
    settings();
    await screen.findByText('git.example.com', { selector: 'p' });
    for (const host of ['github.com', 'gitlab.com']) {
      expect(within(row(host)).getByText('Not connected')).toBeInTheDocument();
      expect(within(row(host)).getByRole('button', { name: 'Connect' })).toBeInTheDocument();
    }
  });

  it('does not list a common host twice once it is added', async () => {
    settings({}, [hostFixture({ host: 'github.com', kind: 'github', username: 'octo' })]);
    await screen.findByText('github.com', { selector: 'p' });
    expect(screen.getAllByText('github.com', { selector: 'p' })).toHaveLength(1);
    expect(within(row('github.com')).getByText(/Signed in as @octo/)).toBeInTheDocument();
    expect(within(row('gitlab.com')).getByRole('button', { name: 'Connect' })).toBeInTheDocument();
  });

  it('lists a host the backend offers without a token as ready to connect, with nothing to remove or change', async () => {
    settings({}, [hostFixture({ host: 'github.com', kind: 'github', hasToken: false, username: null, verifiedAt: null })]);
    await screen.findByText('github.com', { selector: 'p' });
    const offered = row('github.com');
    expect(within(offered).getByText('Not connected')).toBeInTheDocument();
    expect(within(offered).getByRole('button', { name: 'Connect' })).toBeInTheDocument();
    expect(within(offered).queryByRole('button', { name: 'Remove github.com' })).not.toBeInTheDocument();
    expect(within(offered).queryByRole('button', { name: 'Test' })).not.toBeInTheDocument();
    expect(within(offered).queryByRole('checkbox', { name: 'Read only' })).not.toBeInTheDocument();
  });

  it('says a host Lattice will not publish to is read only, and lets that be switched', async () => {
    const gitReviewSaveForgeHost = vi.fn().mockResolvedValue(ok(hostFixture({ readOnly: false })));
    const { user } = settings({ gitReviewSaveForgeHost }, [
      hostFixture({ host: 'a.example.com', readOnly: true, aliases: ['git-a'], apiBase: 'https://a.example.com/api/v4' }),
      hostFixture({ host: 'b.example.com', readOnly: false }),
    ]);
    await screen.findByText('a.example.com', { selector: 'p' });
    const readOnly = row('a.example.com');
    expect(within(readOnly).getByText(/Reading only: Lattice won't publish to this host/)).toBeInTheDocument();
    expect(within(readOnly).getByRole('checkbox', { name: /Read only/ })).toBeChecked();
    expect(within(row('b.example.com')).queryByText(/Reading only/)).not.toBeInTheDocument();

    await user.click(within(readOnly).getByRole('checkbox', { name: /Read only/ }));
    expect(gitReviewSaveForgeHost).toHaveBeenCalledWith({
      host: 'a.example.com',
      kind: 'gitlab',
      apiBase: 'https://a.example.com/api/v4',
      aliases: ['git-a'],
      readOnly: false,
    });
    await user.click(within(row('b.example.com')).getByRole('checkbox', { name: /Read only/ }));
    expect(gitReviewSaveForgeHost).toHaveBeenLastCalledWith(expect.objectContaining({ host: 'b.example.com', readOnly: true }));
  });

  it('says what the token is for and that it stays in the keychain', async () => {
    settings();
    await screen.findByText('git.example.com', { selector: 'p' });
    const note = screen.getByText(/It stays in your keychain: never in the database, a prompt or a log/);
    expect(note).toHaveTextContent('Nothing is sent to a host until you add it');
    expect(note).toHaveTextContent('pull requests and merge requests');
  });

  it('says why the list could not be read', async () => {
    renderWithApi(<ForgeHostsSettings />, { gitReviewForgeHosts: vi.fn().mockResolvedValue(failed('The keychain is locked')) });
    expect(await screen.findByRole('alert')).toHaveTextContent("The hosts couldn't be listed: The keychain is locked");
  });
});

describe('connecting a host', () => {
  it('asks for the token in the host’s own words, saves it and asks the host who it belongs to', async () => {
    const gitReviewSaveForgeHost = vi.fn().mockResolvedValue(ok(hostFixture({ host: 'github.com', kind: 'github' })));
    const gitReviewTestForgeHost = vi.fn().mockResolvedValue(ok(userFixture({ login: 'octo' })));
    const { user } = settings({ gitReviewSaveForgeHost, gitReviewTestForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(within(row('github.com')).getByRole('button', { name: 'Connect' }));

    const form = screen.getByRole('form', { name: 'Token for github.com' });
    expect(within(form).getByText(/Make a fine-grained personal access token/)).toBeInTheDocument();
    for (const scope of ['Pull requests: read and write', 'Contents: read', 'Metadata: read']) {
      expect(within(form).getByText(scope)).toBeInTheDocument();
    }
    const field = within(form).getByLabelText('Token');
    expect(field).toHaveAttribute('type', 'password');
    await user.type(field, 'ghp_secret');
    await user.click(within(form).getByRole('button', { name: 'Save and check' }));

    expect(gitReviewSaveForgeHost).toHaveBeenCalledWith({ host: 'github.com', kind: 'github', apiBase: null, aliases: [], token: 'ghp_secret' });
    expect(gitReviewTestForgeHost).toHaveBeenCalledWith('github.com');
    await waitFor(() => expect(toasts().map((toast) => toast.title)).toEqual(['Connected to GitHub']));
    expect(toasts()[0]?.message).toBe('Signed in as @octo.');
    // The token is gone from the page once it is kept.
    await waitFor(() => expect(screen.queryByRole('form', { name: 'Token for github.com' })).not.toBeInTheDocument());
    expect(document.body.innerHTML).not.toContain('ghp_secret');
  });

  it('keeps the token in the box and says why when the host would not take it', async () => {
    const gitReviewSaveForgeHost = vi.fn().mockResolvedValue(ok(hostFixture({ host: 'gitlab.com' })));
    const gitReviewTestForgeHost = vi.fn().mockResolvedValue(failed('Bad credentials'));
    const { user } = settings({ gitReviewSaveForgeHost, gitReviewTestForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(within(row('gitlab.com')).getByRole('button', { name: 'Connect' }));
    const form = screen.getByRole('form', { name: 'Token for gitlab.com' });
    await user.type(within(form).getByLabelText('Token'), 'glpat-x');
    await user.click(within(form).getByRole('button', { name: 'Save and check' }));
    expect(await within(form).findByRole('alert')).toHaveTextContent("Saved, but gitlab.com didn't accept it: Bad credentials");
    expect(within(form).getByLabelText('Token')).toHaveValue('glpat-x');
    expect(toasts()).toEqual([]);
  });

  it('says why a host could not be saved', async () => {
    const { user } = settings({ gitReviewSaveForgeHost: vi.fn().mockResolvedValue(failed('The keychain is locked')) });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(within(row('gitlab.com')).getByRole('button', { name: 'Connect' }));
    const form = screen.getByRole('form', { name: 'Token for gitlab.com' });
    await user.type(within(form).getByLabelText('Token'), 'x');
    await user.click(within(form).getByRole('button', { name: 'Save and check' }));
    expect(await within(form).findByRole('alert')).toHaveTextContent('The keychain is locked');
  });

  it('has nothing to send without a token, and can be given up', async () => {
    const gitReviewSaveForgeHost = vi.fn();
    const { user } = settings({ gitReviewSaveForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(within(row('gitlab.com')).getByRole('button', { name: 'Connect' }));
    const form = screen.getByRole('form', { name: 'Token for gitlab.com' });
    expect(within(form).getByRole('button', { name: 'Save and check' })).toBeDisabled();
    await user.click(within(form).getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByRole('form', { name: 'Token for gitlab.com' })).not.toBeInTheDocument();
    expect(gitReviewSaveForgeHost).not.toHaveBeenCalled();
  });

  it('replaces a token and keeps the host as it was set up', async () => {
    const gitReviewSaveForgeHost = vi.fn().mockResolvedValue(ok(hostFixture()));
    const gitReviewTestForgeHost = vi.fn().mockResolvedValue(ok(userFixture()));
    const configured = hostFixture({ aliases: ['git-work'], apiBase: 'https://git.example.com/api/v4' });
    const { user } = settings({ gitReviewSaveForgeHost, gitReviewTestForgeHost }, [configured]);
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(within(row('git.example.com')).getByRole('button', { name: 'Replace token' }));
    await user.type(screen.getByLabelText('Token'), 'new-token');
    await user.click(screen.getByRole('button', { name: 'Save and check' }));
    expect(gitReviewSaveForgeHost).toHaveBeenCalledWith({
      host: 'git.example.com',
      kind: 'gitlab',
      apiBase: 'https://git.example.com/api/v4',
      aliases: ['git-work'],
      token: 'new-token',
    });
  });
});

describe('adding a host of your own', () => {
  it('takes its address as people write it, its kind and a token', async () => {
    const gitReviewSaveForgeHost = vi.fn().mockResolvedValue(ok(hostFixture({ host: 'git.corp.example', kind: 'github' })));
    const gitReviewTestForgeHost = vi.fn().mockResolvedValue(ok(userFixture({ login: 'octo' })));
    const { user } = settings({ gitReviewSaveForgeHost, gitReviewTestForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(screen.getByRole('button', { name: 'Add host…' }));
    const form = screen.getByRole('form', { name: 'Add a code host' });

    await user.type(within(form).getByLabelText('Host'), 'https://Git.Corp.example/');
    expect(within(form).getByRole('button', { name: 'GitHub Enterprise' })).toHaveAttribute('aria-pressed', 'true');
    await user.click(within(form).getByRole('button', { name: 'GitLab, self-managed' }));
    expect(within(form).getByText(/Make a personal access token/)).toBeInTheDocument();
    await user.click(within(form).getByRole('button', { name: 'GitHub Enterprise' }));
    await user.type(within(form).getByLabelText('Token'), 'ghe-token');
    await user.click(within(form).getByRole('button', { name: 'Add and check' }));

    expect(gitReviewSaveForgeHost).toHaveBeenCalledWith({
      host: 'git.corp.example',
      kind: 'github',
      apiBase: null,
      aliases: [],
      token: 'ghe-token',
    });
    expect(gitReviewTestForgeHost).toHaveBeenCalledWith('git.corp.example');
    await waitFor(() => expect(screen.queryByRole('form', { name: 'Add a code host' })).not.toBeInTheDocument());
  });

  it('can say what else the host is called, and where its API is', async () => {
    const gitReviewSaveForgeHost = vi.fn().mockResolvedValue(ok(hostFixture()));
    const gitReviewTestForgeHost = vi.fn().mockResolvedValue(ok(userFixture()));
    const { user } = settings({ gitReviewSaveForgeHost, gitReviewTestForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(screen.getByRole('button', { name: 'Add host…' }));
    const form = screen.getByRole('form', { name: 'Add a code host' });
    await user.type(within(form).getByLabelText('Host'), 'git.corp.example');
    await user.type(within(form).getByLabelText('Token'), 't');
    await user.type(within(form).getByLabelText('API address'), 'https://git.corp.example/api/v3');
    await user.type(within(form).getByLabelText('Also known as'), 'git-work, git.internal');
    await user.click(within(form).getByRole('button', { name: 'Add and check' }));
    expect(gitReviewSaveForgeHost).toHaveBeenCalledWith({
      host: 'git.corp.example',
      kind: 'github',
      apiBase: 'https://git.corp.example/api/v3',
      aliases: ['git-work', 'git.internal'],
      token: 't',
    });
  });

  it('has nothing to add without a host and a token', async () => {
    const { user } = settings();
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(screen.getByRole('button', { name: 'Add host…' }));
    const submit = screen.getByRole('button', { name: 'Add and check' });
    expect(submit).toBeDisabled();
    await user.type(screen.getByLabelText('Host'), 'git.corp.example');
    expect(submit).toBeDisabled();
    await user.type(screen.getByLabelText('Token'), 't');
    expect(submit).toBeEnabled();
  });
});

describe('testing and removing', () => {
  it('asks the host again who the token is for, and says when it is refused', async () => {
    const gitReviewTestForgeHost = vi.fn().mockResolvedValueOnce(ok(userFixture())).mockResolvedValueOnce(failed('Bad credentials'));
    const { user } = settings({ gitReviewTestForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    // The button says it is testing until the host has answered.
    const test = () => within(row('git.example.com')).findByRole('button', { name: 'Test' });
    await user.click(await test());
    expect(gitReviewTestForgeHost).toHaveBeenLastCalledWith('git.example.com');
    expect(toasts()).toEqual([]);
    await user.click(await test());
    await waitFor(() => expect(toasts()).toHaveLength(1));
    expect(toasts()[0]).toMatchObject({ title: "git.example.com didn't accept the token", message: 'Bad credentials' });
  });

  it('removes a host, and its token with it, only after being asked twice', async () => {
    const gitReviewRemoveForgeHost = vi.fn().mockResolvedValue(ok(null));
    const { user } = settings({ gitReviewRemoveForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(screen.getByRole('button', { name: 'Remove git.example.com' }));
    const dialog = await screen.findByRole('dialog');
    expect(dialog).toHaveTextContent('Its token is deleted from your keychain.');
    expect(gitReviewRemoveForgeHost).not.toHaveBeenCalled();
    await user.click(within(dialog).getByRole('button', { name: /^Remove/ }));
    await waitFor(() => expect(gitReviewRemoveForgeHost).toHaveBeenCalledWith('git.example.com'));
  });

  it('keeps a host the person decided not to remove', async () => {
    const gitReviewRemoveForgeHost = vi.fn();
    const { user } = settings({ gitReviewRemoveForgeHost });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(screen.getByRole('button', { name: 'Remove git.example.com' }));
    await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Cancel' }));
    expect(gitReviewRemoveForgeHost).not.toHaveBeenCalled();
  });

  it('says why a host could not be removed', async () => {
    const { user } = settings({ gitReviewRemoveForgeHost: vi.fn().mockResolvedValue(failed('The keychain is locked')) });
    await screen.findByText('git.example.com', { selector: 'p' });
    await user.click(screen.getByRole('button', { name: 'Remove git.example.com' }));
    await user.click(within(await screen.findByRole('dialog')).getByRole('button', { name: /^Remove/ }));
    await waitFor(() => expect(toasts()[0]).toMatchObject({ title: "Couldn't remove git.example.com", message: 'The keychain is locked' }));
  });
});
