import { Editor, resolveExtensions } from '@tiptap/core';
import { describe, expect, it } from 'vitest';

import { createExtensions } from '../extensions';

describe('createExtensions', () => {
  it('registers every extension name exactly once', () => {
    // StarterKit bundles its own Link (and others) since tiptap 3; a second
    // registration makes tiptap warn "Duplicate extension names found" on
    // every editor mount and can double-apply input rules.
    const names = resolveExtensions(createExtensions()).map((extension) => extension.name);
    const duplicates = names.filter((name, index) => names.indexOf(name) !== index);
    expect(duplicates).toEqual([]);
  });

  it('registers every extension name exactly once with the slash menu enabled', () => {
    // The editable mount passes `slashMenu`; the guard above only covers the
    // read-only extension set, so the `/` extension needs its own check.
    const names = resolveExtensions(
      createExtensions({
        placeholder: 'Write…',
        slashMenu: { onStateChange: () => {}, onKeyDown: () => false },
      }),
    ).map((extension) => extension.name);
    const duplicates = names.filter((name, index) => names.indexOf(name) !== index);
    expect(duplicates).toEqual([]);
    expect(names).toContain('slashMenu');
  });

  it('keeps link and code block after disabling the StarterKit copies', () => {
    const names = resolveExtensions(createExtensions()).map((extension) => extension.name);
    expect(names.filter((name) => name === 'link')).toHaveLength(1);
    expect(names.filter((name) => name === 'codeBlock')).toHaveLength(1);
  });
});

describe('links to a file on this computer', () => {
  const html = '<p><a href="file:///etc/hosts.txt">hosts</a> <a href="FILE:///etc/hosts.txt">again</a> <a href="src/main.rs#L3">main</a></p>';
  const drawn = (fileLinks?: () => boolean): string => {
    const editor = new Editor({ extensions: createExtensions({ fileLinks }), content: html, editable: false });
    const out = editor.getHTML();
    editor.destroy();
    return out;
  };

  it('are no links unless the viewer draws file chips, and a link into the folder stays one', () => {
    for (const html of [drawn(), drawn(() => false)]) {
      expect(html).not.toContain('file:');
      expect(html).not.toContain('FILE:');
      expect(html).toContain('href="src/main.rs#L3"');
      expect(html).toContain('hosts');
    }
  });

  it('are links where file chips are drawn', () => {
    expect(drawn(() => true)).toContain('href="file:///etc/hosts.txt"');
  });
});
