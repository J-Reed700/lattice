import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { HostLink } from '../HostLink';

const openExternalUrl = vi.hoisted(() => vi.fn(async () => true));
vi.mock('@/utils/openExternalUrl', () => ({ openExternalUrl }));

beforeEach(() => openExternalUrl.mockClear());

describe('a link to a page on the code host', () => {
  it('is opened by the app, and the webview goes nowhere', () => {
    render(<HostLink href="https://git.example.com/team/app/-/pipelines/9">Open</HostLink>);
    const link = screen.getByRole('link', { name: 'Open' });
    expect(link).toHaveAttribute('href', 'https://git.example.com/team/app/-/pipelines/9');
    // `fireEvent` returns false when the default action was cancelled.
    expect(fireEvent.click(link)).toBe(false);
    expect(openExternalUrl).toHaveBeenCalledWith('https://git.example.com/team/app/-/pipelines/9');
    // A middle click would otherwise open it in the webview.
    expect(fireEvent(link, new MouseEvent('auxclick', { bubbles: true, cancelable: true, button: 1 }))).toBe(false);
    expect(openExternalUrl).toHaveBeenCalledTimes(1);
  });

  it.each(['javascript:alert(1)', 'file:///etc/hosts', 'data:text/html,x', '/relative', '', null, undefined])(
    'is not drawn for %s',
    (href) => {
      const { container } = render(<HostLink href={href}>Open</HostLink>);
      expect(container).toBeEmptyDOMElement();
    },
  );
});
