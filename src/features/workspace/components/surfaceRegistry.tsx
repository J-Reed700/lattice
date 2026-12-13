import { lazy, type ComponentType, type LazyExoticComponent } from 'react';

import {
  Bookmark,
  BookOpenCheck,
  Columns3,
  FolderTree,
  GitCompareArrows,
  Home,
  LibraryBig,
  MessageCircle,
  NotebookPen,
  Search,
  type LucideIcon,
} from 'lucide-react';

import type { WorkspaceSurfaceId } from '../model/surfaces';

export interface WorkspaceSurfaceDefinition {
  id: WorkspaceSurfaceId;
  icon: LucideIcon;
  Component: LazyExoticComponent<ComponentType>;
}

// Every surface is lazy-loaded so Layout never pulls feature bundles into the initial chunk.
const Dashboard = lazy(() =>
  import('@/features/dashboard').then((m) => ({ default: m.Dashboard })),
);
const SearchInterface = lazy(() =>
  import('@/features/search/components/SearchInterface').then((m) => ({ default: m.SearchInterface })),
);
const FileTree = lazy(() =>
  import('@/features/files/components/FileTree').then((m) => ({ default: m.FileTree })),
);
const JournalWorkspace = lazy(() =>
  import('@/features/journal').then((m) => ({ default: m.JournalWorkspace })),
);
const ChatView = lazy(() =>
  import('@/features/chat').then((m) => ({ default: m.ChatView })),
);
const ReferenceInbox = lazy(() =>
  import('@/features/references').then((m) => ({ default: m.ReferenceInbox })),
);
const ExplorerPage = lazy(() =>
  import('@/features/explorer').then((m) => ({ default: m.ExplorerPage })),
);
const LearningStudioPage = lazy(() =>
  import('@/features/learning').then((m) => ({ default: m.LearningStudioPage })),
);
const ReviewPage = lazy(() =>
  import('@/features/git-review').then((m) => ({ default: m.ReviewPage })),
);
const ComparePage = lazy(() =>
  import('@/features/compare').then((m) => ({ default: m.ComparePage })),
);

export const WORKSPACE_SURFACE_REGISTRY: Record<WorkspaceSurfaceId, WorkspaceSurfaceDefinition> = {
  home: { id: 'home', icon: Home, Component: Dashboard },
  search: { id: 'search', icon: Search, Component: SearchInterface },
  files: { id: 'files', icon: LibraryBig, Component: FileTree },
  journals: { id: 'journals', icon: NotebookPen, Component: JournalWorkspace },
  chat: { id: 'chat', icon: MessageCircle, Component: ChatView },
  references: { id: 'references', icon: Bookmark, Component: ReferenceInbox },
  explorer: { id: 'explorer', icon: FolderTree, Component: ExplorerPage },
  studio: { id: 'studio', icon: BookOpenCheck, Component: LearningStudioPage },
  review: { id: 'review', icon: GitCompareArrows, Component: ReviewPage },
  compare: { id: 'compare', icon: Columns3, Component: ComparePage },
};
