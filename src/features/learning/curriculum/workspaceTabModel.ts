import type { StudyTab } from '@/lib/studyActivity';

/**
 * A tab the workspace shows. The Study destination opens Lessons, and the
 * Practical and Drills destinations open Practice, so none of them is a tab.
 */
export type WorkspaceTab = Exclude<StudyTab, 'study' | 'practical' | 'drills'>;

/** The two views of the Sources tab. */
export type SourcesView = 'library' | 'maintenance';

export const WORKSPACE_PANEL_ID = 'workspace-panel';
export const WORKSPACE_TAB_ID_PREFIX = 'workspace-tab';

const TAB_LABEL: Record<WorkspaceTab, string> = {
  lessons: 'Lessons',
  workbench: 'Practice',
  quizzes: 'Quizzes',
  recall: 'Recall',
  notebook: 'Notebook',
  tutor: 'Tutor',
  sources: 'Sources',
  plan: 'Plan',
  canvas: 'Canvas',
  portability: 'Import & export',
  starting_point: 'Starting point',
};

const PRIMARY_IDS = ['lessons', 'workbench', 'quizzes', 'recall', 'notebook', 'tutor', 'sources'] as const satisfies readonly WorkspaceTab[];
const MORE_IDS = ['plan', 'canvas', 'portability'] as const satisfies readonly WorkspaceTab[];

type TabEntry = { id: WorkspaceTab; label: string };

const entry = (id: WorkspaceTab): TabEntry => ({ id, label: TAB_LABEL[id] });

/**
 * The tabs of the strip, and those behind its More menu. A course that is
 * still a draft only has Lessons and Sources, and Import & export.
 */
export function visibleTabs(activeProgram: boolean): { primary: TabEntry[]; more: TabEntry[] } {
  const primary = PRIMARY_IDS.filter((id) => activeProgram || id === 'lessons' || id === 'sources');
  const more = MORE_IDS.filter((id) => activeProgram || id === 'portability');
  return { primary: primary.map(entry), more: more.map(entry) };
}

/**
 * The attributes that name the workspace panel: by its tab when the strip
 * shows one, else by what the tab is called.
 */
export function panelNaming(tab: WorkspaceTab, activeProgram: boolean) {
  return visibleTabs(activeProgram).primary.some((item) => item.id === tab)
    ? { 'aria-labelledby': `${WORKSPACE_TAB_ID_PREFIX}-${tab}` }
    : { 'aria-label': TAB_LABEL[tab] };
}
