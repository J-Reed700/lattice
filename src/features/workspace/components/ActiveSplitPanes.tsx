import { Suspense, useCallback, useRef, type ReactNode } from 'react';

import { useLocation } from 'react-router';

import { SectionErrorBoundary } from '@/components/ErrorBoundary';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import { toast } from '@/stores/toastStore';

import { SecondaryPaneHeader } from './SecondaryPaneHeader';
import { SplitPaneDivider } from './SplitPaneDivider';
import { WORKSPACE_SURFACE_REGISTRY } from './surfaceRegistry';
import { getWorkspaceSurface, resolveSurfaceFromPathname, type WorkspaceSurfaceId } from '../model/surfaces';
import { openInNewWindow } from '../services/windowLauncher';
import { useSplitPaneStore } from '../stores/splitPaneStore';

export interface ActiveSplitPanesProps {
  secondarySurface: WorkspaceSurfaceId;
  children: ReactNode;
}

function SecondaryPaneLoading() {
  return (
    <div className="flex h-full items-center justify-center">
      <p className="text-sm text-text-muted">Loading…</p>
    </div>
  );
}

/**
 * Active split-pane layout loaded on demand once a secondary surface is opened.
 */
export function ActiveSplitPanes({ secondarySurface, children }: ActiveSplitPanesProps) {
  const containerRef = useRef<HTMLDivElement>(null);
  const location = useLocation();
  const navigate = useAppNavigate();

  const splitRatio = useSplitPaneStore((state) => state.splitRatio);
  const setSecondarySurface = useSplitPaneStore((state) => state.setSecondarySurface);
  const setSplitRatio = useSplitPaneStore((state) => state.setSplitRatio);
  const resetSplitRatio = useSplitPaneStore((state) => state.resetSplitRatio);
  const closeSplit = useSplitPaneStore((state) => state.closeSplit);

  const primarySurface = resolveSurfaceFromPathname(location.pathname);

  const handleSwapPanes = useCallback(() => {
    if (!primarySurface) return;
    const nextPrimaryPath = getWorkspaceSurface(secondarySurface).path;
    const nextSecondary = primarySurface;
    setSecondarySurface(nextSecondary);
    navigate(nextPrimaryPath);
  }, [navigate, primarySurface, secondarySurface, setSecondarySurface]);

  const handlePopOut = useCallback(() => {
    void openInNewWindow(secondarySurface).then((result) => {
      if (result.ok) {
        closeSplit();
      } else {
        toast.error("Couldn't open a new window", { message: result.error });
      }
    });
  }, [closeSplit, secondarySurface]);

  const secondaryMeta = getWorkspaceSurface(secondarySurface);
  const SecondaryComponent = WORKSPACE_SURFACE_REGISTRY[secondarySurface].Component;

  return (
    <div
      ref={containerRef}
      data-testid="workspace-shell"
      data-split-active="true"
      className="relative my-2 mr-2 flex min-h-0 min-w-0 flex-1 flex-row overflow-hidden rounded-xl bg-bg shadow-sheet"
    >
      <div
        data-testid="workspace-primary-pane"
        style={{ flexBasis: `${splitRatio * 100}%` }}
        className="relative flex min-h-0 min-w-0 flex-col overflow-hidden"
      >
        {children}
      </div>

      <SplitPaneDivider
        ratio={splitRatio}
        containerRef={containerRef}
        onResize={setSplitRatio}
        onReset={resetSplitRatio}
      />

      <section
        aria-label={`${secondaryMeta.label} split pane`}
        data-testid="workspace-secondary-pane"
        data-surface={secondarySurface}
        style={{ flexBasis: `${(1 - splitRatio) * 100}%` }}
        className="relative flex min-h-0 min-w-0 flex-col overflow-hidden bg-bg"
      >
        <SecondaryPaneHeader
          surface={secondarySurface}
          canSwap={primarySurface !== null}
          onSelectSurface={setSecondarySurface}
          onSwapPanes={handleSwapPanes}
          onPopOut={handlePopOut}
          onClose={closeSplit}
        />
        <div className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
          <SectionErrorBoundary sectionName={secondaryMeta.label} resetKeys={[secondarySurface]}>
            <Suspense fallback={<SecondaryPaneLoading />}>
              <div key={secondarySurface} className="h-full min-h-0">
                <SecondaryComponent />
              </div>
            </Suspense>
          </SectionErrorBoundary>
        </div>
      </section>
    </div>
  );
}
