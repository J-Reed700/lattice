import { EditorState, type Extension } from '@codemirror/state';
import { EditorView } from '@codemirror/view';
import { afterEach, describe, expect, it } from 'vitest';

import { viewerTheme } from '../viewerTheme';

const views: EditorView[] = [];
function openEditor(extensions: Extension = []) {
  const view = new EditorView({ parent: document.body, state: EditorState.create({ doc: 'let x = 1;\n', extensions }) });
  views.push(view);
  return view;
}

/** Every rule CodeMirror has written into the page, one per line. */
const pageRules = () =>
  [...document.querySelectorAll('style')].flatMap((style) => (style.textContent ?? '').split('\n')).filter(Boolean);

/**
 * The rules of a theme: CodeMirror gives each theme a class of its own, added
 * to the editor, and scopes the theme's selectors under it.
 */
function themeRules(extension: Extension) {
  const plain = openEditor();
  const themed = openEditor(extension);
  const scopes = [...themed.dom.classList].filter((name) => !plain.dom.classList.contains(name));
  const own = new RegExp(`^\\.${scopes[0]}(?![0-9a-z])`);
  return { scopes, rules: pageRules().filter((rule) => own.test(rule)) };
}

afterEach(() => {
  for (const view of views.splice(0)) view.destroy();
});

describe('viewerTheme', () => {
  it('adds one theme to the editor and takes nothing from it', () => {
    const plain = openEditor();
    const themed = openEditor(viewerTheme);
    expect([...themed.dom.classList].filter((name) => !plain.dom.classList.contains(name))).toHaveLength(1);
    expect([...plain.dom.classList].filter((name) => !themed.dom.classList.contains(name))).toEqual([]);
  });

  it('draws the editor, its gutters, selection, brackets and find bar from the shared code palette', () => {
    const { rules } = themeRules(viewerTheme);
    const css = rules.join('\n');
    for (const token of ['--code-fg', '--code-bg', '--code-gutter-fg', '--code-selection', '--code-match-bg', '--code-invalid', '--code-divider']) {
      expect(css).toContain(`var(${token})`);
    }
    for (const selector of ['.cm-scroller', '.cm-gutters', '.cm-lineNumbers .cm-gutterElement', '.cm-matchingBracket', '.cm-panels', '.cm-searchMatch']) {
      expect(css).toContain(selector);
    }
  });

  it('sets the mono face at reading size, filling the height it is given', () => {
    const { scopes, rules } = themeRules(viewerTheme);
    const editorRule = rules.find((rule) => rule.startsWith(`.${scopes[0]} {`));
    expect(editorRule).toContain('font-size: 12.5px');
    expect(editorRule).toContain('JetBrains Mono');
    expect(editorRule).toContain('height: 100%');
  });
});
