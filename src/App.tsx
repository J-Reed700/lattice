import { useEffect } from 'react';

import { RouterProvider } from 'react-router/dom';

import { ToastContainer } from './components/Toast';
import { TooltipProvider } from './components/ui/tooltip';
import { useCourseTurnEndListener } from './features/learning/api/useCourseTurnEndListener';
import { FirstRunGate } from './features/model/components/FirstRun';
import { useDownloadedModelsListener } from './features/model/hooks/useDownloadedModelsListener';
import { useDownloadsListener } from './features/model/hooks/useDownloads';
import { useModelWarmupListener } from './features/model/hooks/useModelWarmupListener';
import { useVaultConflictListener } from './features/vault/hooks/useVaultConflictListener';
import { useVaultFocusRescan } from './features/vault/hooks/useVaultFocusRescan';
import { useVaultImportListener } from './features/vault/hooks/useVaultImportListener';
import { useVaultWriteErrorListener } from './features/vault/hooks/useVaultWriteErrorListener';
import { useAppInitialization } from './hooks/useAppInitialization';
import { useApplyTheme } from './hooks/useApplyTheme';
import { useNativeShutdown } from './hooks/useNativeShutdown';
import { preloadAppShell, router } from './routes';
import { requestWindowReload } from './shared/runtime/reloadGuard';

function App() {
  const initialization = useAppInitialization();
  const shutdown = useNativeShutdown();

  useApplyTheme();

  useEffect(() => {
    preloadAppShell();
  }, []);

  // Single-mount IPC listeners. Each must be mounted exactly once or every
  // event is applied twice. See each hook's docs.
  useDownloadsListener();
  useModelWarmupListener();
  useVaultWriteErrorListener();
  useVaultImportListener();
  useVaultConflictListener();
  useVaultFocusRescan();
  useDownloadedModelsListener();
  useCourseTurnEndListener();

  const startupError = initialization.status === 'error'
    ? initialization.error
    : (!shutdown.ready ? shutdown.error : null);

  if (startupError === null && (initialization.status === 'pending' || !shutdown.ready)) {
    return (
      <div className="flex h-screen items-center justify-center bg-bg">
        <span className="font-serif text-lg font-semibold text-text-tertiary">Lattice</span>
      </div>
    );
  }

  if (startupError !== null) {
    return (
      <div className="flex h-screen items-center justify-center bg-bg">
        <div className="max-w-sm px-6 text-center">
          <p className="font-serif text-lg font-semibold text-text-primary">Lattice couldn't start.</p>
          <p className="mt-2 text-sm text-text-secondary">{startupError}</p>
          <button
            type="button"
            onClick={() => void requestWindowReload()}
            className="mt-5 inline-flex h-8 items-center rounded-md border border-border-default bg-surface px-3 text-sm font-medium text-text-primary transition-colors duration-fast hover:bg-surface-raised"
          >
            Try again
          </button>
        </div>
      </div>
    );
  }

  return (
    <TooltipProvider>
        <div inert={shutdown.isQuitting || undefined}>
          <AppContent />
        </div>
        {shutdown.isQuitting && (
          <div role="status" className="fixed inset-0 z-100 flex flex-col items-center justify-center gap-4 bg-bg/90 text-text-primary">
            <span>Saving your work before quitting…</span>
            {shutdown.canCancelQuit && <button type="button" onClick={() => void shutdown.cancelQuit()} className="rounded-md border border-border-default bg-surface px-4 py-2 text-sm focus-visible:outline focus-visible:outline-2 focus-visible:outline-accent">
              Keep working
            </button>}
          </div>
        )}
        {shutdown.error && (
          <div role="alert" className="fixed bottom-4 left-1/2 z-100 max-w-lg -translate-x-1/2 rounded-lg border border-border-default bg-surface px-5 py-4 text-sm text-text-primary shadow-lg">
            {shutdown.error}
          </div>
        )}
        {/* Mounted after initialization, so the first-run check still runs
            once the database bridge has answered. */}
        <FirstRunGate />
    </TooltipProvider>
  );
}

function AppContent() {
  return (
    <>
      <RouterProvider router={router} />
      <ToastContainer />
    </>
  );
}

export default App;
