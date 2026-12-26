import { Editor } from '@tiptap/core';
import { Markdown } from 'tiptap-markdown';
import { describe, expect, it, vi } from 'vitest';

import { reply } from '@/tests/replyFixtures';
import { drawReply, markFor, type ReplyPiece } from '@/utils/replyPieces';

import { createExtensions } from '../extensions';
import { ClaimMarks, claimMarksKey, type ClaimMark } from '../extensions/claimMarks';

import type { DecorationSet } from '@tiptap/pm/view';

/** The text each claim was drawn over, keyed by its index, in a rendered answer. */
function markedText(parts: ReplyPiece[], claims: ClaimMark[]): Map<string, string> {
  const editor = new Editor({
    extensions: [
      ...createExtensions(),
      ClaimMarks.configure({ getClaims: () => claims }),
      Markdown.configure({ html: false }),
    ],
    content: drawReply(parts).markdown,
    editable: false,
  });
  const plugin = editor.state.plugins.find((candidate) => candidate.spec.key === claimMarksKey);
  const set = plugin?.props.decorations?.call(plugin, editor.state) as DecorationSet;
  const marked = new Map<string, string>();
  for (const decoration of set.find()) {
    const attrs = (decoration as unknown as { type: { attrs: Record<string, string> } }).type.attrs;
    marked.set(
      `${attrs['data-claim']}:${attrs.class}`,
      editor.state.doc.textBetween(decoration.from, decoration.to),
    );
  }
  editor.destroy();
  return marked;
}

describe('ClaimMarks', () => {
  it('finds a sentence the verifier cut from raw markdown in the rendered answer', () => {
    const marked = markedText(
      reply('- The relationship is **non-linear**. Below ~30% cover the benefit is about half ', 2, '.'),
      [{ sentence: '- The relationship is **non-linear**.', verdict: 'supported' }],
    );

    expect(marked.get('0:claim claim-supported')).toBe('The relationship is non-linear');
  });

  it('marks doubt on the words it is about, a reference inside them and all', () => {
    const marked = markedText(
      reply('Thermal imagery overstates what residents feel by a factor of three ', 4, ', so quote air temperature.'),
      [{
        sentence: 'Thermal imagery overstates what residents feel by a factor of three, so quote air temperature.',
        verdict: 'unsupported',
      }],
    );

    expect(marked.get('0:claim claim-unsupported')).toBe(
      `Thermal imagery overstates what residents feel by a factor of three ${markFor(0)}, so quote air temperature`,
    );
  });

  it('gives a sentence said twice to each verdict in reading order', () => {
    const marked = markedText(
      reply('Canopy cover lowers air temperature ', 1, '.\n\nCanopy cover lowers air temperature ', 2, '.'),
      [
        { sentence: 'Canopy cover lowers air temperature.', verdict: 'supported' },
        { sentence: 'Canopy cover lowers air temperature.', verdict: 'contradicted' },
      ],
    );

    expect([...marked.keys()]).toEqual(['0:claim claim-supported', '1:claim claim-contradicted']);
  });

  it('leaves unmarked what it cannot find or cannot tell apart', () => {
    const marked = markedText(reply('Canopy cover lowers air temperature across the pooled studies.'), [
      { sentence: 'A sentence the answer never contained at all.', verdict: 'unsupported' },
      // Too short to be sure it is this sentence and not the same words elsewhere.
      { sentence: 'Canopy cover.', verdict: 'unsupported' },
    ]);

    expect(marked.size).toBe(0);
  });

  describe('a claim in the page', () => {
    const sentence = 'Canopy cover lowers air temperature across the pooled studies.';
    const claims: ClaimMark[] = [{ sentence, verdict: 'supported' }];

    /** Renders one claimed sentence and presses `key` on it, counting the clicks that follow. */
    function withClaim(
      options: { activatable?: boolean },
      check: (claim: HTMLElement, press: (key: string) => { prevented: boolean; clicks: number }) => void,
    ) {
      const host = document.createElement('div');
      document.body.appendChild(host);
      const editor = new Editor({
        element: host,
        extensions: [
          ...createExtensions(),
          ClaimMarks.configure({ getClaims: () => claims, ...options }),
          Markdown.configure({ html: false }),
        ],
        content: sentence,
        editable: false,
      });
      try {
        const claim = editor.view.dom.querySelector<HTMLElement>('[data-claim="0"]');
        expect(claim).not.toBeNull();
        const onClick = vi.fn();
        claim!.addEventListener('click', onClick);
        check(claim!, (key) => {
          const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true });
          claim!.dispatchEvent(event);
          return { prevented: event.defaultPrevented, clicks: onClick.mock.calls.length };
        });
      } finally {
        editor.destroy();
        host.remove();
      }
    }

    it('is only marked, not a button, unless the host acts on it', () => {
      withClaim({}, (claim, press) => {
        expect(claim).not.toHaveAttribute('role');
        expect(claim).not.toHaveAttribute('tabindex');
        expect(press('Enter')).toEqual({ prevented: false, clicks: 0 });
      });
    });

    it('is a button that Enter and Space click when the host does', () => {
      withClaim({ activatable: true }, (claim, press) => {
        expect(claim).toHaveAttribute('role', 'button');
        expect(claim).toHaveAttribute('tabindex', '0');
        expect(press('Enter')).toEqual({ prevented: true, clicks: 1 });
        expect(press(' ')).toEqual({ prevented: true, clicks: 2 });
      });
    });
  });
});
