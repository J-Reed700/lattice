import type { ReactNode } from 'react';

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { MemoryRouter, useLocation } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { useToastStore } from '@/stores/toastStore';
import { renderWithApi } from '@/tests/renderWithApi';

import { failed, ok } from '../../__tests__/fixtures';
import { linkedReviewFixture } from '../../components/forge/__tests__/forgeFixtures';
import { usePasteChangeRequest } from '../usePasteChangeRequest';

type Api = Parameters<typeof renderWithApi>[1];

function Where() {
  const { pathname, search } = useLocation();
  return <p data-testid="where">{pathname + search}</p>;
}

function Page({ root, onNeedsHost }: { root: string | null; onNeedsHost: () => void }) {
  usePasteChangeRequest({ root, onNeedsHost });
  return (
    <div>
      <input aria-label="A field" />
      <textarea aria-label="A box" />
      <p>The page</p>
      <Where />
    </div>
  );
}

function mount(api: Api = {}, root: string | null = '/code/app') {
  const onNeedsHost = vi.fn();
  const gitReviewOpenChangeRequest = vi.fn().mockResolvedValue(ok(linkedReviewFixture({ id: 'r9' })));
  const wrap = (children: ReactNode) => <MemoryRouter initialEntries={['/review']}>{children}</MemoryRouter>;
  renderWithApi(wrap(<Page root={root} onNeedsHost={onNeedsHost} />), { gitReviewOpenChangeRequest, ...api });
  return { onNeedsHost, gitReviewOpenChangeRequest };
}

/** A paste with `text` on the clipboard, aimed at `target`. */
function paste(target: Element, text: string) {
  const event = new Event('paste', { bubbles: true, cancelable: true });
  Object.defineProperty(event, 'clipboardData', { value: { getData: (type: string) => (type === 'text/plain' ? text : '') } });
  fireEvent(target, event);
  return event;
}

const LINK = 'https://git.example.com/team/app/-/merge_requests/12';

beforeEach(() => {
  useToastStore.setState({ toasts: [] });
});

describe('pasting a link anywhere on the page', () => {
  it('opens the change request it names, in the repository on show, and goes to its review', async () => {
    const { gitReviewOpenChangeRequest } = mount();
    const event = paste(screen.getByText('The page'), `  ${LINK}\n`);
    expect(event.defaultPrevented).toBe(true);
    await waitFor(() => expect(gitReviewOpenChangeRequest).toHaveBeenCalledWith({ url: LINK }, '/code/app'));
    await waitFor(() => expect(screen.getByTestId('where')).toHaveTextContent('/review?review=r9'));
  });

  it('opens it with no repository when the page is showing none', async () => {
    const { gitReviewOpenChangeRequest } = mount({}, null);
    paste(document.body, LINK);
    await waitFor(() => expect(gitReviewOpenChangeRequest).toHaveBeenCalledWith({ url: LINK }, null));
  });

  it('leaves a link pasted into a field to the field', () => {
    const { gitReviewOpenChangeRequest } = mount();
    for (const label of ['A field', 'A box']) {
      const event = paste(screen.getByLabelText(label), LINK);
      expect(event.defaultPrevented).toBe(false);
    }
    expect(gitReviewOpenChangeRequest).not.toHaveBeenCalled();
  });

  it('leaves any text that is not one link alone', () => {
    const { gitReviewOpenChangeRequest } = mount();
    for (const text of ['', '12', 'see the link', `read ${LINK} today`, 'ftp://x.test/a']) {
      const event = paste(document.body, text);
      expect(event.defaultPrevented).toBe(false);
    }
    expect(gitReviewOpenChangeRequest).not.toHaveBeenCalled();
  });

  it('says why it could not be opened, and offers the hosts', async () => {
    const { onNeedsHost } = mount({ gitReviewOpenChangeRequest: vi.fn().mockResolvedValue(failed('Lattice has no token for git.example.com.')) });
    paste(document.body, LINK);
    await waitFor(() => expect(useToastStore.getState().toasts).toHaveLength(1));
    const toast = useToastStore.getState().toasts[0];
    expect(toast).toMatchObject({ type: 'error', title: "Couldn't open that link", message: 'Lattice has no token for git.example.com.' });
    expect(screen.getByTestId('where')).toHaveTextContent('/review');
    toast?.action?.onClick();
    expect(onNeedsHost).toHaveBeenCalledTimes(1);
  });
});
