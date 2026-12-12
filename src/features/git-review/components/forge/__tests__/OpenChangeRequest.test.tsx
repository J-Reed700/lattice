import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { renderWithApi } from '@/tests/renderWithApi';
import { ErrorCode } from '@/types/api/errorCodes';

import '@/tests/interactionDom';

import { hostFixture, linkedReviewFixture, projectFixture, refFixture, summaryFixture } from './forgeFixtures';
import { ok, repositoryFixture, ROOT } from '../../../__tests__/fixtures';
import { ChangeRequestPicker } from '../ChangeRequestPicker';
import { OpenChangeRequest } from '../OpenChangeRequest';

type Api = Parameters<typeof renderWithApi>[1];

function Where() {
  const { pathname, search } = useLocation();
  return <p data-testid="where">{pathname + search}</p>;
}

/** A refusal as the transport hands it over: the backend's words and its code. */
const refused = (code: string, message: string) => ({ ok: false as const, error: message, details: { code, message, details: null } });

function open(api: Api = {}, { projects = [projectFixture()], hosts = [hostFixture()] } = {}) {
  const backend = {
    gitReviewForgeProjects: vi.fn().mockResolvedValue(ok(projects)),
    gitReviewForgeHosts: vi.fn().mockResolvedValue(ok(hosts)),
    gitReviewListChangeRequests: vi.fn().mockResolvedValue(ok([])),
    gitReviewOpenChangeRequest: vi.fn().mockResolvedValue(ok(linkedReviewFixture({ id: 'r9' }))),
    ...api,
  };
  const view = renderWithApi(
    <MemoryRouter initialEntries={['/review']}>
      <OpenChangeRequest repository={repositoryFixture()} />
      <Where />
    </MemoryRouter>,
    backend,
  );
  return { ...view, ...backend, user: userEvent.setup() };
}

const field = () => screen.getByRole('textbox', { name: 'Link or number' });
/** The repository's project is known once the backend has said which remotes are on a connected host. */
const projectKnown = () => screen.findByText('team/app', { selector: 'p' });
const where = () => screen.getByTestId('where').textContent;

beforeEach(() => {
  localStorage.clear();
});

describe('opening by link', () => {
  it('opens the review of the change request a link names, with the local clone, and goes to it', async () => {
    const { user, gitReviewOpenChangeRequest } = open();
    const link = 'https://git.example.com/team/app/-/merge_requests/12';
    await user.type(field(), link);
    await user.click(screen.getByRole('button', { name: 'Open' }));
    expect(gitReviewOpenChangeRequest).toHaveBeenCalledWith({ url: link }, ROOT);
    await waitFor(() => expect(where()).toBe('/review?review=r9'));
  });

  it('has nothing to open until the text is a link or a number', async () => {
    const { user, gitReviewOpenChangeRequest } = open();
    expect(screen.getByRole('button', { name: 'Open' })).toBeDisabled();
    await user.type(field(), 'merge please');
    expect(screen.getByRole('button', { name: 'Open' })).toBeDisabled();
    expect(screen.getByText('That is neither a link nor a number.')).toBeInTheDocument();
    expect(gitReviewOpenChangeRequest).not.toHaveBeenCalled();
  });
});

describe('opening by number', () => {
  it.each(['12', '#12', '!12'])('opens %s in the repository’s project', async (typed) => {
    const { user, gitReviewOpenChangeRequest } = open();
    await projectKnown();
    await user.type(field(), typed);
    await user.click(screen.getByRole('button', { name: 'Open' }));
    expect(gitReviewOpenChangeRequest).toHaveBeenCalledWith({ ref: refFixture({ number: 12 }) }, ROOT);
  });

  it('asks which project when the repository has remotes on more than one', async () => {
    const other = projectFixture({ host: 'git.other.test', path: 'ops/tools' });
    const { user, gitReviewOpenChangeRequest } = open({}, { projects: [projectFixture(), other], hosts: [hostFixture(), hostFixture({ host: 'git.other.test' })] });
    await user.type(field(), '7');
    await user.selectOptions(await screen.findByRole('combobox', { name: /Project/ }), 'ops/tools on git.other.test');
    await user.click(screen.getByRole('button', { name: 'Open' }));
    expect(gitReviewOpenChangeRequest).toHaveBeenCalledWith({ ref: { host: 'git.other.test', project: 'ops/tools', number: 7 } }, ROOT);
  });

  it('says a number has nowhere to point when no remote is on a connected host', async () => {
    const { user } = open({}, { projects: [], hosts: [hostFixture()] });
    await user.type(field(), '12');
    expect(await screen.findByText(/None of this repository's remotes is on a host you've connected/)).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Open' })).toBeDisabled();
  });
});

describe('when it cannot be opened', () => {
  async function refusal(message: ReturnType<typeof refused>, link: string, hosts = [hostFixture()]) {
    const view = open({ gitReviewOpenChangeRequest: vi.fn().mockResolvedValue(message) }, { hosts });
    await view.user.type(field(), link);
    await view.user.click(screen.getByRole('button', { name: 'Open' }));
    return { ...view, alert: await screen.findByRole('alert') };
  }
  const link = 'https://git.example.com/team/app/-/merge_requests/12';

  it('says the host is not connected, and how to connect it', async () => {
    const { alert, user } = await refusal(refused(ErrorCode.NOT_FOUND, 'No host serves that link.'), 'https://elsewhere.test/a/b/pull/3');
    expect(alert).toHaveTextContent("Lattice isn't connected to elsewhere.test.");
    expect(alert).toHaveTextContent('No host serves that link.');
    await user.click(within(alert).getByRole('button', { name: 'Add the host…' }));
    expect(await screen.findByRole('dialog', { name: 'Code hosts' })).toBeInTheDocument();
  });

  it('says there is no token for a host that has none, and opens the hosts', async () => {
    const { alert, user } = await refusal(refused(ErrorCode.UNAUTHORIZED, 'Add a token for git.example.com.'), link, [
      hostFixture({ hasToken: false, username: null }),
    ]);
    expect(alert).toHaveTextContent('There is no token for git.example.com yet.');
    await user.click(within(alert).getByRole('button', { name: 'Open code hosts…' }));
    expect(await screen.findByRole('dialog', { name: 'Code hosts' })).toBeInTheDocument();
  });

  it('says the host did not let the token in, with the host’s reason', async () => {
    const { alert } = await refusal(refused(ErrorCode.PERMISSION_DENIED, 'The token can’t read this project.'), link);
    expect(alert).toHaveTextContent("git.example.com didn't let the token in.");
    expect(alert).toHaveTextContent('The token can’t read this project.');
    expect(within(alert).getByRole('button', { name: 'Open code hosts…' })).toBeInTheDocument();
  });

  it('says it could not be found, with nothing to mend', async () => {
    const { alert } = await refusal(refused(ErrorCode.NOT_FOUND, 'There is no merge request !12 in team/app.'), link);
    expect(alert).toHaveTextContent('That one could not be found.');
    expect(alert).toHaveTextContent('There is no merge request !12 in team/app.');
    expect(within(alert).queryByRole('button')).not.toBeInTheDocument();
  });

  it('gives any other refusal in the backend’s words alone', async () => {
    const { alert } = await refusal(refused(ErrorCode.HTTP_STATUS, 'git.example.com answered 502.'), link);
    expect(alert.textContent).toBe('git.example.com answered 502.');
  });

  it('stays where it was, and clears the refusal when the text changes', async () => {
    const { alert, user } = await refusal(refused(ErrorCode.NOT_FOUND, 'Not found.'), link);
    expect(alert).toBeInTheDocument();
    expect(where()).toBe('/review');
    await user.type(field(), '1');
    expect(screen.queryByRole('alert')).not.toBeInTheDocument();
  });
});

describe('before any host is connected', () => {
  it('says what connecting is for, and that nothing is sent until then', async () => {
    open({}, { projects: [], hosts: [] });
    expect(await screen.findByText(/Connect GitHub or GitLab to open its pull requests and merge requests here/)).toBeInTheDocument();
    expect(screen.getByText(/Nothing is sent to a host until you do/)).toBeInTheDocument();
  });
});

describe('before any host has a token', () => {
  it('says the same of the hosts the backend always lists, which hold no token yet', async () => {
    const untouched = (host: string, kind: 'github' | 'gitlab') => hostFixture({ host, kind, hasToken: false, username: null, verifiedAt: null });
    open({}, { projects: [], hosts: [untouched('github.com', 'github'), untouched('gitlab.com', 'gitlab')] });
    expect(await screen.findByText(/Connect GitHub or GitLab to open its pull requests and merge requests here/)).toBeInTheDocument();
  });
});

describe('choosing from a list', () => {
  it('lists what you were asked to review, and opens the one picked by its reference', async () => {
    const picked = summaryFixture({ ref: refFixture({ number: 31 }), reference: '!31', title: 'Fix the parser' });
    const gitReviewListChangeRequests = vi.fn().mockResolvedValue(ok([picked, summaryFixture()]));
    const { user, gitReviewOpenChangeRequest } = open({ gitReviewListChangeRequests });
    const row = await screen.findByRole('button', { name: /Fix the parser/ });
    expect(row).toHaveTextContent('!31');
    expect(gitReviewListChangeRequests).toHaveBeenCalledWith(projectFixture(), { reviewRequested: true, mine: false, open: true, text: null });
    await user.click(row);
    expect(gitReviewOpenChangeRequest).toHaveBeenCalledWith({ ref: refFixture({ number: 31 }) }, ROOT);
    await waitFor(() => expect(where()).toBe('/review?review=r9'));
  });
});

describe('the lists', () => {
  function picker(api: Api = {}, onPick = vi.fn()) {
    const gitReviewListChangeRequests = vi.fn().mockResolvedValue(ok([summaryFixture()]));
    const view = renderWithApi(<ChangeRequestPicker project={projectFixture()} onPick={onPick} />, { gitReviewListChangeRequests, ...api });
    return { ...view, gitReviewListChangeRequests, onPick, user: userEvent.setup() };
  }

  it('offers what was requested of you, what is yours and every open one, each asked of the host on its own', async () => {
    const { user, gitReviewListChangeRequests } = picker();
    await screen.findByText('Add column strip');
    await user.click(screen.getByRole('tab', { name: 'Yours' }));
    await user.click(screen.getByRole('tab', { name: 'All open' }));
    expect(gitReviewListChangeRequests.mock.calls.map(([, query]) => query)).toEqual([
      { reviewRequested: true, mine: false, open: true, text: null },
      { reviewRequested: false, mine: true, open: true, text: null },
      { reviewRequested: false, mine: false, open: true, text: null },
    ]);
  });

  it('shows each change request’s reference, title, author, state and age', async () => {
    picker();
    const row = await screen.findByRole('button', { name: /Add column strip/ });
    expect(row).toHaveTextContent('!12');
    expect(row).toHaveTextContent('Alice Ng · open ·');
  });

  it('says so when nobody asked for a review, and when nothing is open, in the host’s own noun', async () => {
    const { user } = picker({ gitReviewListChangeRequests: vi.fn().mockResolvedValue(ok([])) });
    expect(await screen.findByText('Nobody has asked you to review a merge request here.')).toBeInTheDocument();
    await user.click(screen.getByRole('tab', { name: 'All open' }));
    expect(await screen.findByText('No open merge requests.')).toBeInTheDocument();
  });

  it('shows why the host would not list them', async () => {
    picker({ gitReviewListChangeRequests: vi.fn().mockResolvedValue(refused(ErrorCode.UNAUTHORIZED, 'The token was refused.')) });
    expect(await screen.findByRole('alert')).toHaveTextContent('The token was refused.');
  });

  it('hands over the one picked', async () => {
    const { user, onPick } = picker();
    await user.click(await screen.findByRole('button', { name: /Add column strip/ }));
    expect(onPick).toHaveBeenCalledWith(summaryFixture());
  });
});
