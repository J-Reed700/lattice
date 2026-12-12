import { useCallback, useContext, useEffect, useRef } from 'react';

import { UNSAFE_DataRouterContext, useBlocker, type BlockerFunction } from 'react-router';

import { dirtyPaths, useUnsavedGuard } from '@/features/file-edit';

import { flushColumnEdits } from '../stores/editViewStore';

function Blocking({ reviewId, root }: { reviewId: string; root: string }) {
  const guard = useUnsavedGuard();
  // The review stays open for a link that only changes what it shows (a file, a line); another page, another review
  // or the start screen end it, and with it the columns the edits are typed in.
  const unsavedWork = useCallback<BlockerFunction>(
    ({ currentLocation, nextLocation }) => {
      const staysHere =
        currentLocation.pathname === nextLocation.pathname &&
        new URLSearchParams(nextLocation.search).get('review') === reviewId;
      if (staysHere) return false;
      flushColumnEdits();
      return dirtyPaths(root).length > 0;
    },
    [reviewId, root],
  );
  const blocker = useBlocker(unsavedWork);
  const latest = useRef(blocker);
  latest.current = blocker;

  useEffect(() => {
    if (blocker.state !== 'blocked') return;
    void guard(root, dirtyPaths(root)).then((proceed) => {
      const current = latest.current;
      if (current.state !== 'blocked') return;
      if (proceed) current.proceed();
      else current.reset();
    });
  }, [blocker.state, guard, root]);

  return null;
}

/**
 * Asks before the person leaves the open review for another page, another
 * review or the start screen with unsaved edits in its repository: save them,
 * discard them, or stay. Renders nothing.
 */
export function ReviewLeaveGuard({ reviewId, root }: { reviewId: string; root: string }) {
  // A blocker needs the data router the app runs in; a tree without one has no page to leave for.
  const dataRouter = useContext(UNSAFE_DataRouterContext);
  return dataRouter ? <Blocking reviewId={reviewId} root={root} /> : null;
}
