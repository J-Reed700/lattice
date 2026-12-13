import { Fragment } from 'react';

import { FolderOpen, GitBranch, Link2, MessageSquarePlus, Pencil, type LucideIcon } from 'lucide-react';

import { describeLines } from '../model/chatFocus';
import { shortcutFor, type ReviewAction } from '../model/keymap';
import { SELECTION_ACTIONS, type ActionState, type SelectionAction } from '../model/selectionActions';

import type { LineSelection } from '../stores/reviewViewStore';

const ACTIONS: Record<SelectionAction, { label: string; Icon: LucideIcon; key: ReviewAction }> = {
  comment: { label: 'Comment', Icon: MessageSquarePlus, key: 'comment' },
  suggest: { label: 'Suggest', Icon: Pencil, key: 'suggestChange' },
  ask: { label: 'Ask', Icon: GitBranch, key: 'askTangent' },
  copyLink: { label: 'Copy link', Icon: Link2, key: 'copyLink' },
  explore: { label: 'Explore', Icon: FolderOpen, key: 'exploreLines' },
};

export interface SelectionBarProps {
  selection: LineSelection;
  state: Record<SelectionAction, ActionState>;
  onAction: (action: SelectionAction) => void;
}

/**
 * What can be done with the lines the reader picked (design §12.12), in a bar
 * that floats against them: comment, suggest a change, ask a tangent, copy a
 * link, open them in Explorer. The diff view places it so it never covers the
 * lines; each button names its key, and one that cannot apply says why.
 */
export function SelectionBar({ selection, state, onAction }: SelectionBarProps) {
  return (
    <div role="toolbar" aria-label={`Actions for ${describeLines(selection)}`} className="review-selection-bar">
      {SELECTION_ACTIONS.map((action) => {
        const { label, Icon, key } = ACTIONS[action];
        const { enabled, reason } = state[action];
        const shortcut = shortcutFor(key);
        return (
          <Fragment key={action}>
            {action === 'copyLink' && <span aria-hidden="true" className="review-selection-bar__divider" />}
            <button
              type="button"
              disabled={!enabled}
              title={enabled ? `${label}${shortcut ? ` (${shortcut})` : ''}` : `${label}: ${reason}`}
              className="review-selection-bar__button"
              onClick={() => onAction(action)}
            >
              <Icon aria-hidden="true" />
              <span>{label}</span>
            </button>
          </Fragment>
        );
      })}
    </div>
  );
}
