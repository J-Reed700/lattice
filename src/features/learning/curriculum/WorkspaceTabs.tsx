import type { ReactNode } from 'react';

import { ChevronDown } from 'lucide-react';

import { Menu, MenuItem } from '@/components/ui/Menu';
import { NavigationTabs } from '@/components/ui/NavigationTabs';
import { visibleTabs, WORKSPACE_PANEL_ID, WORKSPACE_TAB_ID_PREFIX, type WorkspaceTab } from '@/features/learning/curriculum/workspaceTabModel';
import { StudyHabitsBar, type FrameworkAction } from '@/features/learning/habits';
import { ProgramTangentsTrigger } from '@/features/learning/tangents/ProgramTangents';

/** The tabs of a course workspace, with the tools that sit beside them and the ones behind More. */
export function WorkspaceTabs({ tab, activeProgram, saving, dueCount, syllabus, onSelect, onSelectMore, onReselect, onSelectFramework }: {
  tab: WorkspaceTab;
  activeProgram: boolean;
  /** A save is in flight, so the tab cannot change. */
  saving: boolean;
  /** Recall cards due, shown on the Recall tab. */
  dueCount: number;
  /** The course journey, in its compact form. */
  syllabus: ReactNode;
  onSelect: (tab: WorkspaceTab) => void;
  onSelectMore: (tab: WorkspaceTab) => void;
  /** A press on the tab that is already selected. */
  onReselect: (tab: WorkspaceTab) => void;
  onSelectFramework: (action: FrameworkAction) => void;
}) {
  const { primary, more } = visibleTabs(activeProgram);
  const moreActive = more.some((item) => item.id === tab);
  return (
    <nav aria-label="Module workspace" className="studio-workspace-tabs">
      <NavigationTabs
        label="Program workspace"
        value={tab}
        disabled={saving}
        options={primary.map((item) => ({ ...item, badge: item.id === 'recall' && dueCount ? dueCount : undefined }))}
        onValueChange={onSelect}
        onReselect={onReselect}
        idPrefix={WORKSPACE_TAB_ID_PREFIX}
        panelId={WORKSPACE_PANEL_ID}
        actions={
          <div className="ml-auto flex flex-wrap items-center gap-1 py-1">
            <div className="inline-flex items-center gap-0.5">
              {syllabus}
              <ProgramTangentsTrigger />
            </div>
            {activeProgram && <span aria-hidden="true" className="mx-1 h-4 w-px bg-border-subtle" />}
            {activeProgram && <StudyHabitsBar onSelectFramework={onSelectFramework} />}
            <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-border-subtle" />
            <Menu
              label="More workspace tools"
              trigger={
                <button
                  type="button"
                  aria-current={moreActive ? 'page' : undefined}
                  className={`group inline-flex h-8 items-center gap-1 rounded-lg px-2.5 text-xs font-medium transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
                    moreActive
                      ? 'bg-accent-muted text-accent'
                      : 'text-text-secondary hover:bg-surface-raised hover:text-text-primary'
                  }`}
                >
                  More <ChevronDown size={13} aria-hidden="true" className="transition-transform group-data-[state=open]:rotate-180" />
                </button>
              }
            >
              {more.map((item) => (
                <MenuItem key={item.id} aria-current={tab === item.id ? 'page' : undefined} onSelect={() => onSelectMore(item.id)}>
                  {item.label}
                </MenuItem>
              ))}
            </Menu>
          </div>
        }
      />
    </nav>
  );
}
