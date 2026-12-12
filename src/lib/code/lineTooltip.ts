import { StateEffect, StateField, type Extension } from '@codemirror/state';
import { EditorView, showTooltip, tooltips, type Tooltip } from '@codemirror/view';

/**
 * Puts the tooltip under a line, or takes it away with `null`. A line past the
 * end of the document means the last line.
 */
export const setTooltipLine = StateEffect.define<number | null>();

/**
 * One tooltip under a line of the file, at the start of its text, for what a reader can do with the lines
 * they picked. The tooltip is the owner's element (`host`): the editor places
 * it, keeps it beside its line as the file scrolls, flips it above when there
 * is no room below, and takes it out of the page when the line goes. What is
 * in it is the owner's, as a React portal puts it there.
 *
 * It sits in the document body, so no part of the page clips it.
 */
export function lineTooltip(host: HTMLElement): Extension {
  host.classList.add('cm-line-tooltip');
  // One `create` for every position, or each move would build the tooltip anew.
  const create = () => ({ dom: host });
  const field = StateField.define<Tooltip | null>({
    create: () => null,
    update(tooltip, transaction) {
      let next = tooltip;
      for (const effect of transaction.effects) {
        if (!effect.is(setTooltipLine)) continue;
        const { doc } = transaction.state;
        next = effect.value === null
          ? null
          : { pos: doc.line(Math.min(Math.max(1, effect.value), doc.lines)).from, above: false, arrow: false, create };
      }
      return next;
    },
    provide: (self) => showTooltip.from(self),
  });
  return [
    field,
    tooltips({ parent: document.body }),
    EditorView.baseTheme({
      '.cm-tooltip.cm-line-tooltip': { border: 'none', backgroundColor: 'transparent' },
    }),
  ];
}
