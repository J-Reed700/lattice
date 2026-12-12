import { useCallback } from 'react';

import { useAppNavigate } from '@/hooks/useAppNavigate';
import { toast } from '@/stores/toastStore';

import { explorerPath, selectionLink } from '../model/selectionActions';
import { useDiscussionViewStore } from '../stores/discussionViewStore';
import { useReviewViewStore, type LineSelection } from '../stores/reviewViewStore';

export interface SelectionActions {
  /** Opens the question box on the lines: the answer becomes a tangent under them. */
  ask: (target: LineSelection) => void;
  /** Puts a reference to the lines on the clipboard. */
  copyLink: (target: LineSelection, oldPath: string | null) => void;
  /** Opens the lines in Explorer: the flip from the Reviewer to the Explorer. */
  explore: (root: string, target: LineSelection) => void;
}

/**
 * What the picked lines' actions do that is not the discussions' (design
 * §12.12): ask a tangent, copy a link, open Explorer. The strip runs them for
 * the keys and the floating bar alike, so a key and a button are one action.
 * `changeRequestUrl` is the linked change request's page, which a link carries.
 */
export function useSelectionActions(changeRequestUrl: string | null): SelectionActions {
  const navigate = useAppNavigate();
  const openAsk = useDiscussionViewStore((state) => state.openAsk);
  const setSelection = useReviewViewStore((state) => state.setSelection);

  const ask = useCallback(
    (target: LineSelection) => {
      // The lines stay picked while they are asked about: the box opens against them.
      setSelection(target);
      openAsk(target);
    },
    [openAsk, setSelection],
  );

  const copyLink = useCallback(
    (target: LineSelection, oldPath: string | null) => {
      const link = selectionLink(target, oldPath, changeRequestUrl);
      void navigator.clipboard
        ?.writeText(link)
        .then(() => toast.success('Link copied', { message: link }))
        .catch(() => toast.error("Couldn't copy the link"));
    },
    [changeRequestUrl],
  );

  const explore = useCallback(
    (root: string, target: LineSelection) => {
      navigate(explorerPath(root, target.path, target.startLine));
    },
    [navigate],
  );

  return { ask, copyLink, explore };
}
