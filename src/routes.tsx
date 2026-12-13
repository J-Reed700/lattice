import { lazy, Suspense, useEffect, useState, type ComponentType, type ReactNode } from 'react';

import { createBrowserRouter, Navigate } from 'react-router';

import {
  DailySectionErrorBoundary,
  ExplorerSectionErrorBoundary,
  FilesSectionErrorBoundary,
  QASectionErrorBoundary,
  ReviewSectionErrorBoundary,
  SearchSectionErrorBoundary,
  SectionErrorBoundary,
  SettingsSectionErrorBoundary,
  StudioSectionErrorBoundary,
} from './components/ErrorBoundary';
import { RootLayout } from './components/RootLayout';

const loadLayout = () => import('./components/Layout');

/**
 * Starts loading the app shell chunk immediately so it finishes in parallel
 * with the backend startup handshake (`useAppInitialization` / `useNativeShutdown`).
 */
export function preloadAppShell(): void {
  void loadLayout().catch(() => {
    // React.lazy retries or surfaces any load error through the error boundary.
  });
}

// Lazy-load the persistent chrome and every route surface so the boot bundle
// reaches first paint and starts the native startup handshake immediately.
const Layout = lazy(async () => ({ default: (await loadLayout()).Layout }));
const Dashboard = lazy(() => import('./features/dashboard').then((m) => ({ default: m.Dashboard })));
const SearchInterface = lazy(() => import('./features/search/components/SearchInterface').then((m) => ({ default: m.SearchInterface })));
const FileTree = lazy(() => import('./features/files/components/FileTree').then((m) => ({ default: m.FileTree })));
const ChatView = lazy(() => import('@/features/chat').then((m) => ({ default: m.ChatView })));
const IngestHub = lazy(() => import('./features/files/components/IngestHub').then((m) => ({ default: m.IngestHub })));
const JournalWorkspace = lazy(() => import('@/features/journal').then((m) => ({ default: m.JournalWorkspace })));
const ReferenceInbox = lazy(() => import('@/features/references').then((m) => ({ default: m.ReferenceInbox })));
const ExplorerPage = lazy(() => import('./features/explorer').then((m) => ({ default: m.ExplorerPage })));
const LearningStudioPage = lazy(() => import('@/features/learning').then((m) => ({ default: m.LearningStudioPage })));
const ReviewPage = lazy(() => import('./features/git-review').then((m) => ({ default: m.ReviewPage })));
const ComparePage = lazy(() => import('./features/compare').then((m) => ({ default: m.ComparePage })));
const Settings = lazy(() => import('./features/settings').then((m) => ({ default: m.Settings })));

const LOADING_REVEAL_DELAY_MS = 120;

const AppShellFallback = () => (
  <div className="flex h-screen items-center justify-center bg-bg">
    <span className="font-serif text-lg font-semibold text-text-tertiary">Lattice</span>
  </div>
);

function PageLoading() {
  // Delay showing the label so fast local chunk loads never flash "Loading…".
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    const timer = setTimeout(() => setVisible(true), LOADING_REVEAL_DELAY_MS);
    return () => clearTimeout(timer);
  }, []);

  if (!visible) {
    return <div className="h-full" aria-busy="true" />;
  }

  return (
    <div className="flex h-full items-center justify-center" role="status" aria-live="polite">
      <p className="text-sm text-text-muted">Loading…</p>
    </div>
  );
}

interface PageProps {
  id: string;
  label: string;
  boundary?: ComponentType<{ children: ReactNode }>;
  children: ReactNode;
}

function Page({ id, label, boundary: Boundary, children }: PageProps) {
  const content = <Suspense fallback={<PageLoading />}>{children}</Suspense>;
  return (
    <div key={id} className="page-enter h-full min-h-0">
      {Boundary ? (
        <Boundary>{content}</Boundary>
      ) : (
        <SectionErrorBoundary sectionName={label}>{content}</SectionErrorBoundary>
      )}
    </div>
  );
}

export const router = createBrowserRouter([
  {
    path: '/',
    element: <RootLayout />,
    children: [
      {
        path: '/',
        element: (
          <SectionErrorBoundary sectionName="Workspace">
            <Suspense fallback={<AppShellFallback />}>
              <Layout />
            </Suspense>
          </SectionErrorBoundary>
        ),
        children: [
          // The journal is the landing surface; Home stays reachable at /home.
          { index: true, element: <Navigate to="/journals" replace /> },
          { path: 'home', element: <Page id="home" label="Home"><Dashboard /></Page> },
          {
            path: 'search',
            element: <Page id="search" label="Search" boundary={SearchSectionErrorBoundary}><SearchInterface /></Page>,
          },
          {
            path: 'files',
            element: <Page id="files" label="Library" boundary={FilesSectionErrorBoundary}><FileTree /></Page>,
          },
          { path: 'chat', element: <Page id="chat" label="Chat" boundary={QASectionErrorBoundary}><ChatView /></Page> },
          { path: 'ingest', element: <Page id="ingest" label="Import"><IngestHub /></Page> },
          {
            path: 'journals',
            element: <Page id="journals" label="Journal" boundary={DailySectionErrorBoundary}><JournalWorkspace /></Page>,
          },
          { path: 'daily', element: <Navigate to="/journals" replace /> },
          { path: 'references', element: <Page id="references" label="References"><ReferenceInbox /></Page> },
          {
            path: 'explorer',
            element: <Page id="explorer" label="Explorer" boundary={ExplorerSectionErrorBoundary}><ExplorerPage /></Page>,
          },
          {
            path: 'studio',
            element: <Page id="studio" label="Studio" boundary={StudioSectionErrorBoundary}><LearningStudioPage /></Page>,
          },
          {
            path: 'review',
            element: <Page id="review" label="Review" boundary={ReviewSectionErrorBoundary}><ReviewPage /></Page>,
          },
          { path: 'compare', element: <Page id="compare" label="Compare"><ComparePage /></Page> },
          {
            path: 'settings',
            element: <Page id="settings" label="Settings" boundary={SettingsSectionErrorBoundary}><Settings /></Page>,
          },
        ],
      },
    ],
  },
]);
