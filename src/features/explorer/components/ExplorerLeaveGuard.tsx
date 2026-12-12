import { useCallback, useContext, useEffect, useRef } from 'react';

import { UNSAFE_DataRouterContext, useBlocker, type BlockerFunction } from 'react-router';

import { dirtyPaths, useUnsavedGuard } from '@/features/file-edit';

import { flushPendingEdit } from '../stores/explorerStore';

function Blocking({ root }: { root: string }) {
  const guard = useUnsavedGuard();
  // Another page is a different path; Explorer's own links only change what is in the address after it.
  const unsavedWork = useCallback<BlockerFunction>(
    ({ currentLocation, nextLocation }) => {
      if (currentLocation.pathname === nextLocation.pathname) return false;
      flushPendingEdit();
      return dirtyPaths(root).length > 0;
    },
    [root],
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
 * Asks before the person leaves Explorer for another page with unsaved edits in
 * the folder: save them, discard them, or stay. Renders nothing.
 */
export function ExplorerLeaveGuard({ root }: { root: string }) {
  // A blocker needs the data router the app runs in; a tree without one has no page to leave for.
  const dataRouter = useContext(UNSAFE_DataRouterContext);
  return dataRouter ? <Blocking root={root} /> : null;
}
