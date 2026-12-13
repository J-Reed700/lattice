import { lazy, Suspense, type ReactNode } from 'react';

import { useSplitPaneStore } from '../stores/splitPaneStore';

const ActiveSplitPanes = lazy(() =>
  import('./ActiveSplitPanes').then((m) => ({ default: m.ActiveSplitPanes })),
);

export interface SplitWorkspaceShellProps {
  children: ReactNode;
}

/**
 * Spatial workspace shell inside Layout.
 *
 * - Single-pane mode (`secondarySurface === null`): renders children directly
 *   with zero extra chrome or split-pane chunks loaded into the initial bundle.
 * - Split mode: lazy-loads `ActiveSplitPanes` to render the primary routed
 *   surface beside a lazy-loaded secondary surface isolated in its own
 *   SectionErrorBoundary + Suspense.
 */
export function SplitWorkspaceShell({ children }: SplitWorkspaceShellProps) {
  const secondarySurface = useSplitPaneStore((state) => state.secondarySurface);

  const singlePane = (
    <div
      data-testid="workspace-shell"
      className="relative my-2 mr-2 flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-xl bg-bg shadow-sheet"
    >
      {children}
    </div>
  );

  if (!secondarySurface) {
    return singlePane;
  }

  return (
    <Suspense fallback={singlePane}>
      <ActiveSplitPanes secondarySurface={secondarySurface}>{children}</ActiveSplitPanes>
    </Suspense>
  );
}
