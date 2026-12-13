import { AskTangentPopover, type CodeTangent } from '@/features/code-tangents';
import type * as Wire from '@/lib/bindings';

import { SelectionBar } from '../components/SelectionBar';
import { sameSelection } from '../model/anchors';
import { availableActions, codeAnchorFor, type SelectionAction } from '../model/selectionActions';
import { useDiscussionViewStore } from '../stores/discussionViewStore';

import type { DiffViewProps } from '../components/DiffView';
import type { RoundRevisions } from '../model/tangents';
import type { LineSelection } from '../stores/reviewViewStore';

export interface UseColumnFloatingArgs {
  file: Wire.FileChangeDto;
  reviewId: string;
  root: string | null;
  round: RoundRevisions;
  comparing: boolean;
  selection: LineSelection | null;
  baseText: string | null;
  headText: string | null;
  onSelect: (selection: LineSelection | null) => void;
  onAction?: (action: SelectionAction) => void;
}

/**
 * Computes what floats against the picked lines in a column: the tangent
 * question popover once "Ask" was chosen, otherwise the selection action bar.
 */
export function useColumnFloating({
  file,
  reviewId,
  root,
  round,
  comparing,
  selection,
  baseText,
  headText,
  onSelect,
  onAction,
}: UseColumnFloatingArgs): DiffViewProps['floating'] {
  const asking = useDiscussionViewStore((state) => state.asking);
  const askDraft = useDiscussionViewStore((state) => state.askDraft);
  const setAskDraft = useDiscussionViewStore((state) => state.setAskDraft);
  const composer = useDiscussionViewStore((state) => state.composer);
  const closeAsk = useDiscussionViewStore((state) => state.closeAsk);
  const setFold = useDiscussionViewStore((state) => state.setFold);
  const setFocusedTangent = useDiscussionViewStore((state) => state.setFocusedTangent);
  const requestReveal = useDiscussionViewStore((state) => state.requestReveal);

  // What floats against the lines picked here: the question box once Ask was chosen, else the bar of actions.
  const picked = !comparing && selection?.path === file.path ? selection : null;
  // The box asks about the lines it was opened on, which must be the lines that are picked: it floats against the pick.
  const questioned = !comparing && asking?.path === file.path && sameSelection(selection, asking) ? asking : null;

  if (questioned && root !== null) {
    const asked = (tangent: CodeTangent) => {
      closeAsk();
      // The answer arrives under the lines, open, and the next thing typed goes to it.
      setFold(tangent.id, true);
      setFocusedTangent(tangent.id);
      requestReveal(tangent.id);
      onSelect(null);
    };
    const anchor = codeAnchorFor({
      root,
      reviewId,
      round,
      selection: questioned,
      oldPath: file.oldPath,
      text: questioned.side === 'base' ? baseText : headText,
    });
    return {
      room: 190,
      node: <AskTangentPopover anchor={anchor} onAsked={asked} onCancel={closeAsk} draft={askDraft} onDraftChange={setAskDraft} />,
    };
  }

  if (picked && composer?.path !== file.path && onAction) {
    return {
      room: 40,
      node: (
        <SelectionBar
          selection={picked}
          state={availableActions({ side: picked.side, status: file.status, root, round })}
          onAction={onAction}
        />
      ),
    };
  }

  return null;
}
