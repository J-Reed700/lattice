import { render } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import { CommentBody } from '../CommentBody';

// The viewer is real here: what keeps a picture or a link out is its allowlist, not the preparation before it.

const WEB = 'https://git.example.com/team/app/-/merge_requests/12';

/** Every `<img>` the page would ask a server for; ProseMirror's own separator is not one. */
const pictures = (container: HTMLElement) => container.querySelectorAll('img:not(.ProseMirror-separator)');

describe('the words of a comment, which nobody here can vouch for', () => {
  it('load no picture, however the Markdown names it', () => {
    const body = [
      '![tracker](https://tracker.test/p.png?secret=1)',
      '![by reference][1]',
      '![spread over lines](\nhttps://tracker.test/q.png\n)',
      '<img src="https://tracker.test/r.png">',
      '![inline](data:image/png;base64,iVBORw0KGgo=)',
      '[1]: https://tracker.test/s.png',
    ].join('\n\n');
    const { container } = render(<CommentBody body={body} suggestion={null} />);
    expect(pictures(container)).toHaveLength(0);
    const placeholders = [...container.querySelectorAll('.chat-figure-placeholder-message')].map((message) => message.textContent);
    expect(placeholders.length).toBeGreaterThan(0);
    expect(new Set(placeholders)).toEqual(new Set(['External images are not shown here']));
  });

  it('are never a link to a file, a script or a page of data', () => {
    const body = [
      '[file](file:///etc/hosts.txt) [script](javascript:alert(1)) [data](data:text/html,x)',
      '[by reference][1] and <file:///etc/passwd.txt>',
      '[1]: file:///etc/hosts.txt',
      'and [the web](https://example.com/a)',
    ].join('\n\n');
    const { container } = render(<CommentBody body={body} suggestion={null} />);
    const links = [...container.querySelectorAll('a')].map((link) => link.getAttribute('href'));
    expect(links).toContain('https://example.com/a');
    expect(links.filter((href) => href !== 'https://example.com/a')).toEqual([]);
  });

  it('keep their words, with a link resolved against the change request, or only its words without one', () => {
    const body = 'See [the doc](../docs/a.md).';
    const linked = render(<CommentBody body={body} suggestion={null} webUrl={WEB} />);
    expect(linked.container.querySelector('a')).toHaveAttribute('href', 'https://git.example.com/team/app/-/docs/a.md');
    linked.unmount();
    const local = render(<CommentBody body={body} suggestion={null} />);
    expect(local.container.querySelector('a')).toBeNull();
    expect(local.container).toHaveTextContent('See the doc.');
  });

  it('keep the code they quote as written', () => {
    const { container } = render(<CommentBody body="Wrap the `<div>` in a `<section>`." suggestion={null} />);
    expect(container).toHaveTextContent('Wrap the <div> in a <section>.');
  });

  it('draw nothing when there is nothing to draw, and a suggestion alone when that is all there is', () => {
    const empty = render(<CommentBody body="<!-- nothing -->" suggestion={null} />);
    expect(empty.container).toBeEmptyDOMElement();
    empty.unmount();
    const only = render(<CommentBody body="" suggestion="let a = 2;" />);
    expect(only.container).toHaveTextContent('let a = 2;');
  });

  it('show a suggestion as the lines to put in place, and an empty one as a request to remove them', () => {
    const { rerender, getByText } = render(<CommentBody body="Use one" suggestion="let a = 1;" />);
    expect(getByText('let a = 1;')).toBeInTheDocument();
    rerender(<CommentBody body="Drop them" suggestion="" />);
    expect(getByText('Remove these lines.')).toBeInTheDocument();
  });
});
