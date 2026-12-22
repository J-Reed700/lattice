import { Editor } from '@tiptap/core';
import StarterKit from '@tiptap/starter-kit';
import { describe, expect, it, vi } from 'vitest';

import { Wikilink } from '../extensions/wikilink';

describe('Wikilink extension', () => {
  it('omits interactive cursor/hover classes and decoration plugins when no onWikilinkClick handler is provided', () => {
    const editor = new Editor({
      extensions: [StarterKit, Wikilink.configure({ onWikilinkClick: undefined })],
      content: '<p>See [[Project Notes]] and <span data-wikilink="">Manual Link</span></p>',
    });

    const html = editor.getHTML();
    expect(html).not.toContain('cursor-pointer');
    expect(html).not.toContain('hover:underline');
    expect(editor.view.dom.querySelector('[data-wikilink-decoration]')).toBeNull();
    editor.destroy();
  });

  it('decorates plain-text [[wikilinks]] outside code when onWikilinkClick is provided', () => {
    const onWikilinkClick = vi.fn();
    const editor = new Editor({
      extensions: [StarterKit, Wikilink.configure({ onWikilinkClick })],
      content: '<p>See [[Project Notes]] and <code>[[Code Text]]</code></p>',
    });

    const decorations = editor.view.dom.querySelectorAll('[data-wikilink-decoration]');
    expect(decorations).toHaveLength(1);
    expect(decorations[0]?.getAttribute('data-wikilink-decoration')).toBe('Project Notes');
    expect(decorations[0]?.className).toContain('cursor-pointer');
    editor.destroy();
  });
});
