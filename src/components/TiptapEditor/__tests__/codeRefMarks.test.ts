import { Editor } from '@tiptap/core';
import { Markdown } from 'tiptap-markdown';
import { describe, expect, it, vi } from 'vitest';

import type { RevisionTargetDto } from '@/lib/bindings';
import { filePiece, said } from '@/tests/replyFixtures';
import { drawReply, type FileTarget } from '@/utils/replyPieces';

import { createExtensions } from '../extensions';
import { CodeRefMarks, codeRefMarksKey } from '../extensions/codeRefMarks';

import type { DecorationSet } from '@tiptap/pm/view';

function chipAttributes(markdown: string, files: readonly FileTarget[]): Record<string, string>[] {
  const editor = new Editor({
    extensions: [
      ...createExtensions(),
      CodeRefMarks.configure({ isEnabled: () => false, getFiles: () => files }),
      Markdown.configure({ html: false }),
    ],
    content: markdown,
    editable: false,
  });
  const plugin = editor.state.plugins.find((candidate) => candidate.spec.key === codeRefMarksKey);
  const set = plugin?.props.decorations?.call(plugin, editor.state) as DecorationSet;
  const attributes = set
    .find()
    .map((decoration) => (decoration as unknown as { type: { attrs: Record<string, string> } }).type.attrs)
    .filter((attrs) => attrs['data-code-ref']);
  editor.destroy();
  return attributes;
}

function drawnRefs(markdown: string, files: readonly FileTarget[], links = true): string[] {
  const editor = new Editor({
    extensions: [
      ...createExtensions(),
      CodeRefMarks.configure({ isEnabled: () => links, getFiles: () => files }),
      Markdown.configure({ html: false }),
    ],
    content: markdown,
    editable: false,
  });
  const plugin = editor.state.plugins.find((candidate) => candidate.spec.key === codeRefMarksKey);
  const set = plugin?.props.decorations?.call(plugin, editor.state) as DecorationSet;
  const refs = set
    .find()
    .map((decoration) => (decoration as unknown as { type: { attrs: Record<string, string> } }).type.attrs)
    .filter((attrs) => attrs['data-code-ref'])
    .map((attrs) => {
      const lines = attrs['data-code-ref-start'] ? `:${attrs['data-code-ref-start']}-${attrs['data-code-ref-end']}` : '';
      return `${attrs['data-code-ref']}${lines}`;
    });
  editor.destroy();
  return refs;
}

describe('CodeRefMarks', () => {
  const reply = [
    said('The loop is in '),
    filePiece(1, 'src/main.rs', 3, 6),
    said(' and `foo:12` is a label; see '),
    { type: 'reference', reference: { written: '[f2]', kind: 'file', number: 2, name: 'README.md', lines: null } } as const,
    said('.\n\n```\nsrc/main.rs:9\n```'),
  ];

  it('draws a chip over each file piece of a folder reply and nothing else', () => {
    const drawn = drawReply(reply, true);
    expect(drawn.markdown).toContain('src/main.rs:3-6');
    expect(drawnRefs(drawn.markdown, drawn.files)).toEqual(['src/main.rs:3-6', 'README.md']);
  });

  it('draws no chip outside a folder reply, where a file piece is inline code', () => {
    const drawn = drawReply(reply);
    expect(drawn.files).toEqual([]);
    expect(drawn.markdown).toContain('`src/main.rs:3-6`');
    expect(drawnRefs(drawn.markdown, drawn.files)).toEqual([]);
  });

  it('does not read a chip from text that looks like a reference', () => {
    expect(drawnRefs('See `src/main.rs:3-6` and src/lib.rs:4.', [])).toEqual([]);
  });

  it('draws a chip over a link whose address points into the folder', () => {
    const markdown = 'See [the entry](src/main.rs#L20-L22) and [the docs](https://example.com/a.rs).';
    expect(drawnRefs(markdown, [])).toEqual(['src/main.rs:20-22']);
    expect(drawnRefs(markdown, [], false)).toEqual([]);
  });

  it('carries the version a review\'s reference points at on its chip, for the host to open', () => {
    const revision: RevisionTargetDto = { at: 'inSnapshot', snapshotId: 's1', side: 'base', path: 'src/a.rs' };
    const files: FileTarget[] = [
      { name: 'src/a.rs', lines: { first: 11, last: 12 }, revision },
      { name: 'src/b.rs', lines: null },
    ];
    const drawn = drawReply(
      [
        { type: 'reference', reference: { written: '[r1]', kind: 'revision', number: 1, name: 'src/a.rs', lines: { first: 11, last: 12 }, revision } },
        said(' and '),
        { type: 'reference', reference: { written: '[f2]', kind: 'file', number: 2, name: 'src/b.rs', lines: null } },
      ],
      true,
    );
    expect(drawn.files).toEqual(files);
    const [first, second] = chipAttributes(drawn.markdown, drawn.files);
    expect(JSON.parse(first?.['data-code-ref-revision'] ?? 'null')).toEqual(revision);
    expect(first).toMatchObject({ 'data-code-ref': 'src/a.rs', 'data-code-ref-start': '11', 'data-code-ref-end': '12', role: 'button', tabindex: '0' });
    expect(second).not.toHaveProperty('data-code-ref-revision');
  });

  it('adds tabindex=0 and activates code-ref chips via Enter and Space keys', () => {
    const drawn = drawReply([said('See '), filePiece(1, 'src/main.rs', 3, 6)], true);
    const host = document.createElement('div');
    document.body.appendChild(host);
    const editor = new Editor({
      element: host,
      extensions: [
        ...createExtensions(),
        CodeRefMarks.configure({ isEnabled: () => true, getFiles: () => drawn.files }),
        Markdown.configure({ html: false }),
      ],
      content: drawn.markdown,
      editable: false,
    });
    try {
      const chip = editor.view.dom.querySelector<HTMLElement>('[data-code-ref="src/main.rs"]');
      expect(chip).not.toBeNull();
      expect(chip).toHaveAttribute('role', 'button');
      expect(chip).toHaveAttribute('tabindex', '0');

      const onClick = vi.fn();
      chip!.addEventListener('click', onClick);

      const enter = new KeyboardEvent('keydown', { key: 'Enter', bubbles: true, cancelable: true });
      chip!.dispatchEvent(enter);
      expect(enter.defaultPrevented).toBe(true);
      expect(onClick).toHaveBeenCalledTimes(1);

      const space = new KeyboardEvent('keydown', { key: ' ', bubbles: true, cancelable: true });
      chip!.dispatchEvent(space);
      expect(space.defaultPrevented).toBe(true);
      expect(onClick).toHaveBeenCalledTimes(2);
    } finally {
      editor.destroy();
      host.remove();
    }
  });
});
