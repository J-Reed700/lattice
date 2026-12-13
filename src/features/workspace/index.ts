export { NavItemContextMenu, type NavItemContextMenuState } from './components/NavItemContextMenu';
export { SecondaryPaneHeader, type SecondaryPaneHeaderProps } from './components/SecondaryPaneHeader';
export { SplitPaneDivider, type SplitPaneDividerProps } from './components/SplitPaneDivider';
export { SplitWorkspaceShell, type SplitWorkspaceShellProps } from './components/SplitWorkspaceShell';
export { WORKSPACE_SURFACE_REGISTRY, type WorkspaceSurfaceDefinition } from './components/surfaceRegistry';
export { useWorkspaceCommands } from './hooks/useWorkspaceCommands';
export {
  buildWorkspaceWindowLabel,
  clampSplitRatio,
  DEFAULT_SPLIT_RATIO,
  defaultSecondarySurface,
  getWorkspaceSurface,
  isWorkspaceSurfaceId,
  MAX_SPLIT_RATIO,
  MIN_SPLIT_RATIO,
  resolveSurfaceFromPathname,
  sanitizeWorkspaceRoute,
  WORKSPACE_SURFACE_IDS,
  WORKSPACE_SURFACES,
  WORKSPACE_WINDOW_LABEL_PREFIX,
  type WorkspaceSurfaceId,
  type WorkspaceSurfaceMeta,
} from './model/surfaces';
export { openInNewWindow, type OpenWindowResult, type WindowLaunchTarget } from './services/windowLauncher';
export { SPLIT_RATIO_STORAGE_KEY, useSplitPaneStore, type SplitPaneState } from './stores/splitPaneStore';
