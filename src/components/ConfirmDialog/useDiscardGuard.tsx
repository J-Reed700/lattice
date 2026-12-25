import { useContext, useRef, useState } from 'react';

import { UNSAFE_DataRouterContext, useBlocker, type Blocker, type BlockerFunction } from 'react-router';

import { ConfirmDialog } from './ConfirmDialog';

interface DiscardGuardOptions {
  /** Whether the form's dialog is open. */
  open: boolean;
  /** Whether closing now would lose something. */
  dirty: boolean;
  onClose: () => void;
}

interface QuestionProps {
  asking: boolean;
  onDiscard: () => void;
  onKeep: () => void;
}

function DiscardQuestion({ asking, onDiscard, onKeep }: QuestionProps) {
  return (
    <ConfirmDialog
      isOpen={asking}
      variant="warning"
      title="Discard what you typed?"
      message="Your changes have not been saved."
      confirmLabel="Discard"
      cancelLabel="Keep editing"
      onConfirm={onDiscard}
      onCancel={onKeep}
    />
  );
}

// The address already shown leaves the form where it is, so going there again is let through.
const leavesPage: BlockerFunction = ({ currentLocation, nextLocation }) =>
  currentLocation.pathname !== nextLocation.pathname || currentLocation.search !== nextLocation.search;

/** The same question, also asked before a shortcut or the palette leaves the page. */
function LeaveQuestion({ asking, onDiscard, onKeep }: QuestionProps) {
  const blocker = useBlocker(leavesPage);
  // The confirm dialog also cancels after a yes, which must not call back a navigation just let go.
  const released = useRef<Blocker | null>(null);

  return (
    <DiscardQuestion
      asking={asking || blocker.state === 'blocked'}
      onDiscard={() => {
        if (blocker.state === 'blocked') {
          released.current = blocker;
          blocker.proceed();
        }
        onDiscard();
      }}
      onKeep={() => {
        if (blocker.state === 'blocked' && released.current !== blocker) blocker.reset();
        onKeep();
      }}
    />
  );
}

/**
 * Keeps a form in a dialog from being thrown away by accident. Unchanged, it
 * closes like any dialog. Changed, a click outside does nothing, and Esc, the X
 * or leaving the page asks first. The form's own Cancel should call `onClose`
 * itself.
 */
export function useDiscardGuard({ open, dirty, onClose }: DiscardGuardOptions) {
  const [asking, setAsking] = useState(false);
  // A blocker needs the data router the app runs in; a tree without one has no page to leave for.
  const dataRouter = useContext(UNSAFE_DataRouterContext);
  // A save that lands while the question is up closes the form: the question goes too.
  if (asking && !open) setAsking(false);

  const question = { asking, onDiscard: onClose, onKeep: () => setAsking(false) };

  return {
    /** For the form's `Dialog`. */
    onOpenChange: (next: boolean) => {
      if (next) return;
      if (dirty) setAsking(true);
      else onClose();
    },
    /** For the form's `DialogContent`. */
    onInteractOutside: (event: Event) => {
      if (dirty) event.preventDefault();
    },
    /** Render beside the form's `Dialog`. */
    confirmDialog:
      // Blocking only while there is something to lose: a router heeds one blocker at a time.
      dataRouter && open && dirty ? <LeaveQuestion {...question} /> : <DiscardQuestion {...question} />,
  };
}
