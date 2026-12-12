import { describe, expect, it } from 'vitest';

import { pictureAlts, prepareMarkdown, resolveLink } from '../forgeMarkdown';

const WEB = 'https://git.example.com/team/app/-/merge_requests/12';

describe('raw HTML a template leaves behind', () => {
  it('drops comments, wherever they are', () => {
    const { text } = prepareMarkdown('Fixes it.\n<!-- Describe your change\n  in a few words -->\nDone.', WEB);
    // The lines the comment was on stay as blank lines, so what was a paragraph apart stays so.
    expect(text).toBe('Fixes it.\n\n\nDone.');
    expect(prepareMarkdown('a <!-- x --> b', WEB).text).toBe('a  b');
  });

  it('turns images and line breaks into Markdown, and drops the formatting tags but not their words', () => {
    const { text, images } = prepareMarkdown(
      '<details><summary>Notes</summary>\n<p>Shown <b>here</b><br>and here</p>\n<img src="https://img.test/a.png" alt="the &quot;strip&quot;">\n</details>',
      WEB,
    );
    expect(images).toEqual(['https://img.test/a.png']);
    expect(text).toContain('Notes');
    expect(text).toContain('Shown here');
    expect(text).toContain('and here');
    expect(text).toContain('![the "strip"](img-1)');
    expect(text).not.toMatch(/<(details|summary|p|b|img|br)/);
  });

  it('leaves what is in a code fence exactly as written', () => {
    const fenced = '```html\n<!-- keep -->\n<img src="https://img.test/a.png">\n[x](javascript:alert(1))\n```';
    const { text, images } = prepareMarkdown(`before\n${fenced}\nafter`, WEB);
    expect(text).toBe(`before\n${fenced}\nafter`);
    expect(images).toEqual([]);
  });
});

describe('what is code', () => {
  it('is a fence of four backticks as a whole, whatever shorter fences it quotes', () => {
    const fenced = '````md\n```html\n<img src="https://img.test/a.png">\n```\n<!-- keep -->\n````';
    const { text, images } = prepareMarkdown(`before\n${fenced}\nafter <b>x</b>`, WEB);
    expect(text).toBe(`before\n${fenced}\nafter x`);
    expect(images).toEqual([]);
  });

  it('is a fence only when it is closed by as long a one, with nothing after it', () => {
    const open = '```js\n<br> not closed\n```` still not closed here\n``` and not here\n[x](javascript:alert(1))\n';
    expect(prepareMarkdown(open, WEB).text).toBe(open.trim());
    const closed = '```js\n<br>\n`````\n[x](javascript:alert(1))';
    expect(prepareMarkdown(closed, WEB).text).toBe('```js\n<br>\n`````\nx');
  });

  it('is not a fence when the line that looks like one holds a backtick of its own', () => {
    const { text, images } = prepareMarkdown('```a`b\n<img src="https://img.test/a.png">', WEB);
    expect(images).toEqual(['https://img.test/a.png']);
    expect(text).toBe('```a`b\n![](img-1)');
  });

  it('is an inline span too: a line keeps what it quotes, and is edited around it', () => {
    const { text, images } = prepareMarkdown(
      'Use `<div>` and ``a ` <b> b`` not `![x](https://img.test/a.png)` but ![y](https://img.test/b.png)<br>done',
      WEB,
    );
    expect(text).toBe('Use `<div>` and ``a ` <b> b`` not `![x](https://img.test/a.png)` but ![y](img-1)  \ndone');
    expect(images).toEqual(['https://img.test/b.png']);
  });

  it('is only text where a backtick is never closed, and a mark of its own in the text is dropped', () => {
    expect(prepareMarkdown('a ` <b>b</b> \uE0000\uE001 c', WEB).text).toBe('a ` b 0 c');
  });
});

describe('links', () => {
  it('resolves a relative one against the change request’s own address', () => {
    expect(prepareMarkdown('[the doc](../docs/a.md) and [root](/team/app)', WEB).text).toBe(
      '[the doc](https://git.example.com/team/app/-/docs/a.md) and [root](https://git.example.com/team/app)',
    );
  });

  it('keeps http, https and mailto, and gives every other scheme back as plain text', () => {
    expect(prepareMarkdown('[a](http://x.test/a) [b](https://x.test/b) [c](mailto:me@x.test)', WEB).text).toBe(
      '[a](http://x.test/a) [b](https://x.test/b) [c](mailto:me@x.test)',
    );
    expect(prepareMarkdown('[bad](javascript:alert(1)) [data](data:text/html,x) [file](file:///etc/passwd)', WEB).text).toBe(
      'bad data file',
    );
  });

  it('checks every link, even ones with nothing between them', () => {
    expect(prepareMarkdown('[a](https://x.test/a)[b](javascript:alert(1))[c](/c)', WEB).text).toBe(
      '[a](https://x.test/a)b[c](https://git.example.com/c)',
    );
  });

  it('has nowhere to resolve a relative link against without an address, and drops it to its words', () => {
    expect(prepareMarkdown('[a](./a.md)', null).text).toBe('a');
    expect(resolveLink('./a.md', null)).toBeNull();
    expect(resolveLink('', null)).toBeNull();
    expect(resolveLink('https://x.test', null)).toBe('https://x.test');
  });
});

describe('pictures', () => {
  it('become references to a list, once each, and the page never has an address to load', () => {
    const { text, images } = prepareMarkdown(
      '![one](https://img.test/a.png) ![again](https://img.test/a.png) ![two](/uploads/b.png) ![blob](data:image/png;base64,AAAA)',
      WEB,
    );
    expect(images).toEqual(['https://img.test/a.png', 'https://git.example.com/uploads/b.png']);
    expect(text).toBe('![one](img-1) ![again](img-1) ![two](img-2) (blob)');
  });

  it('keep their links when they are badges', () => {
    const { text, images } = prepareMarkdown('[![ci](https://img.test/ci.svg)](https://ci.test/run/1)', WEB);
    expect(images).toEqual(['https://img.test/ci.svg']);
    expect(text).toBe('[![ci](img-1)](https://ci.test/run/1)');
  });

  it('are links in a comment, which has no way to ask for a picture', () => {
    const { text, images } = prepareMarkdown('see ![shot](https://img.test/a.png) and ![](https://img.test/b.png)', WEB, 'links');
    expect(images).toEqual([]);
    expect(text).toBe('see [shot](https://img.test/a.png) and [picture](https://img.test/b.png)');
  });

  it('say what each reference was, for its caption', () => {
    const { text } = prepareMarkdown('![first](https://img.test/a.png)\n![](https://img.test/b.png)', WEB);
    expect([...pictureAlts(text)]).toEqual([
      ['img-1', 'first'],
      ['img-2', ''],
    ]);
  });
});

describe('the text as a whole', () => {
  it('is trimmed, and empty when there was nothing', () => {
    expect(prepareMarkdown('\n\n  hello  \n\n', WEB).text).toBe('hello');
    expect(prepareMarkdown('<!-- nothing -->', WEB)).toEqual({ text: '', images: [] });
  });
});
