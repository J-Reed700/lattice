import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactNode } from 'react';

import { ExternalLink, GitBranch, Pencil, Search, X } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { InlineTitleEditor } from '@/components/ui/InlineTitleEditor';
import { useRenameConversation } from '@/features/chat';
import { TangentDock, TangentExpandButton } from '@/features/chat/components/tangents/TangentDock';
import { CourseTangentChat } from '@/features/learning/tangents/CourseTangentChat';
import {
  StudyTangentsContext,
  type StartStudyTangentParams,
  type StudyTangentsContextValue,
  useStudyTangentsContext,
} from '@/features/learning/tangents/StudyTangentSelection';
import { useCourseTangents, useCreateLearningTangent } from '@/features/learning/tangents/useLearningTangents';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type { LearningProgramDto, LearningTangentDto } from '@/lib/bindings';
import { useOptionalConversationsStore } from '@/shared/conversations/conversationsStore';
import { toast } from '@/stores/toastStore';

export interface ProgramTangentsProps {
  program: LearningProgramDto;
  currentModuleId?: string | null;
  currentLessonId?: string | null;
  initialTangentId?: string | null;
  onSelectLesson?: (moduleId: string, lessonId: string) => void;
  children: ReactNode;
}

export function ProgramTangents({
  program,
  currentModuleId,
  currentLessonId,
  initialTangentId,
  onSelectLesson,
  children,
}: ProgramTangentsProps) {
  const [panelOpen, setPanelOpen] = useState(Boolean(initialTangentId));
  const [activeTangentId, setActiveTangentId] = useState<string | null>(initialTangentId ?? null);
  const [scopeFilter, setScopeFilter] = useState<'lesson' | 'all'>('lesson');
  const [searchQuery, setSearchQuery] = useState('');

  const tangentsQuery = useCourseTangents(program.summary.id);
  const createMutation = useCreateLearningTangent();
  const tangents = useMemo(() => tangentsQuery.data ?? [], [tangentsQuery.data]);

  useEffect(() => {
    if (initialTangentId) {
      setActiveTangentId(initialTangentId);
      setPanelOpen(true);
    }
  }, [initialTangentId]);

  const activeTangent = useMemo(
    () => tangents.find((t) => t.conversationId === activeTangentId) ?? null,
    [tangents, activeTangentId],
  );

  const startTangent = useCallback(
    async (params: StartStudyTangentParams) => {
      try {
        const created = await createMutation.mutateAsync({
          programId: program.summary.id,
          moduleId: params.moduleId,
          lessonId: params.lessonId,
          sectionIndex: params.sectionIndex ?? null,
          sectionTitle: params.sectionTitle ?? null,
          selectedText: params.selectedText,
        });
        setActiveTangentId(created.conversationId);
        setPanelOpen(true);
      } catch (error) {
        toast.error("Couldn't start the tangent", {
          message: error instanceof Error ? error.message : String(error),
        });
      }
    },
    [createMutation, program.summary.id],
  );

  const openTangent = useCallback((tangentId: string) => {
    setActiveTangentId(tangentId);
    setPanelOpen(true);
  }, []);

  const openTangentsDrawer = useCallback((filterLessonId?: string | null) => {
    if (filterLessonId) {
      setScopeFilter('lesson');
    }
    setActiveTangentId(null);
    setPanelOpen(true);
  }, []);

  const closeTangentsDrawer = useCallback(() => {
    setPanelOpen(false);
  }, []);

  const contextValue: StudyTangentsContextValue = useMemo(
    () => ({
      programId: program.summary.id,
      tangents,
      activeTangentId,
      isCreating: createMutation.isPending,
      isPanelOpen: panelOpen,
      startTangent,
      openTangent,
      openTangentsDrawer,
      closeTangentsDrawer,
    }),
    [
      activeTangentId,
      closeTangentsDrawer,
      createMutation.isPending,
      openTangent,
      openTangentsDrawer,
      panelOpen,
      program.summary.id,
      startTangent,
      tangents,
    ],
  );

  const lessonTangents = useMemo(
    () => tangents.filter((t) => t.lessonId === currentLessonId),
    [currentLessonId, tangents],
  );

  const filteredTangents = useMemo(() => {
    const base = scopeFilter === 'lesson' && currentLessonId ? lessonTangents : tangents;
    const query = searchQuery.trim().toLowerCase();
    if (!query) return base;
    return base.filter(
      (t) =>
        t.title.toLowerCase().includes(query) ||
        t.selectedText.toLowerCase().includes(query) ||
        (t.sectionTitle ?? '').toLowerCase().includes(query) ||
        t.lessonTitle.toLowerCase().includes(query) ||
        t.moduleTitle.toLowerCase().includes(query),
    );
  }, [currentLessonId, lessonTangents, scopeFilter, searchQuery, tangents]);

  // Group tangents hierarchically by Module -> Lesson
  const groupedModules = useMemo(() => {
    const moduleMap = new Map<
      string,
      {
        moduleId: string;
        moduleTitle: string;
        lessons: Map<string, { lessonId: string; lessonTitle: string; tangents: LearningTangentDto[] }>;
      }
    >();

    // Seed order from program curriculum
    for (const mod of program.modules) {
      moduleMap.set(mod.id, {
        moduleId: mod.id,
        moduleTitle: mod.title,
        lessons: new Map(),
      });
      for (const les of mod.lessons) {
        moduleMap.get(mod.id)!.lessons.set(les.id, {
          lessonId: les.id,
          lessonTitle: les.title,
          tangents: [],
        });
      }
    }

    // Populate with matching tangents
    for (const t of filteredTangents) {
      let mod = moduleMap.get(t.moduleId);
      if (!mod) {
        mod = { moduleId: t.moduleId, moduleTitle: t.moduleTitle, lessons: new Map() };
        moduleMap.set(t.moduleId, mod);
      }
      let les = mod.lessons.get(t.lessonId);
      if (!les) {
        les = { lessonId: t.lessonId, lessonTitle: t.lessonTitle, tangents: [] };
        mod.lessons.set(t.lessonId, les);
      }
      les.tangents.push(t);
    }

    // Filter down to modules with at least one tangent
    return Array.from(moduleMap.values())
      .map((mod) => ({
        ...mod,
        lessons: Array.from(mod.lessons.values()).filter((l) => l.tangents.length > 0),
      }))
      .filter((mod) => mod.lessons.length > 0);
  }, [filteredTangents, program.modules]);

  return (
    <StudyTangentsContext.Provider value={contextValue}>
      <div className="conversation-with-tangents" data-panel-open={panelOpen}>
        <div className="tangent-main">{children}</div>

        {panelOpen && (
          <TangentDock
            id={`course-tangents-${program.summary.id}`}
            label="Course tangents"
            onClose={closeTangentsDrawer}
          >
            {activeTangent ? (
              <CourseTangentChat
                key={activeTangent.conversationId}
                tangent={activeTangent}
                currentModuleId={currentModuleId}
                currentLessonId={currentLessonId}
                onBackToList={() => setActiveTangentId(null)}
                onClose={closeTangentsDrawer}
                onJumpToLesson={(modId, lesId) => {
                  onSelectLesson?.(modId, lesId);
                }}
              />
            ) : (
              <div className="flex h-full min-h-0 flex-1 flex-col bg-surface">
                <header className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border-subtle px-3.5">
                  <div className="flex items-center gap-2">
                    <GitBranch className="h-4 w-4 text-accent" aria-hidden="true" />
                    <h2 className="font-sans text-sm font-semibold tracking-tight text-text-primary">
                      Course Tangents
                    </h2>
                    {tangents.length > 0 && (
                      <span className="rounded-md bg-accent-muted px-1.5 py-0.5 text-xxs font-semibold tabular-nums text-accent">
                        {tangents.length}
                      </span>
                    )}
                  </div>
                  <div className="flex items-center gap-1">
                    <TangentExpandButton />
                    <IconButton label="Close tangents" onClick={closeTangentsDrawer}>
                      <X className="h-4 w-4" />
                    </IconButton>
                  </div>
                </header>

                <div className="shrink-0 space-y-2.5 border-b border-border-subtle p-3">
                  <div className="flex items-center gap-0.5 rounded-lg border border-border-subtle bg-surface-sunken p-1 text-xs">
                    <button
                      type="button"
                      onClick={() => setScopeFilter('lesson')}
                      className={`flex-1 rounded-md py-1 font-medium transition-colors ${
                        scopeFilter === 'lesson'
                          ? 'bg-surface text-text-primary shadow-2xs'
                          : 'text-text-muted hover:text-text-primary'
                      }`}
                    >
                      This Lesson ({lessonTangents.length})
                    </button>
                    <button
                      type="button"
                      onClick={() => setScopeFilter('all')}
                      className={`flex-1 rounded-md py-1 font-medium transition-colors ${
                        scopeFilter === 'all'
                          ? 'bg-surface text-text-primary shadow-2xs'
                          : 'text-text-muted hover:text-text-primary'
                      }`}
                    >
                      All in Course ({tangents.length})
                    </button>
                  </div>

                  {tangents.length > 3 && (
                    <div className="relative">
                      <Search
                        className="pointer-events-none absolute left-2.5 top-2.5 h-3.5 w-3.5 text-text-muted"
                        aria-hidden="true"
                      />
                      <input
                        type="text"
                        value={searchQuery}
                        onChange={(e) => setSearchQuery(e.target.value)}
                        placeholder="Search tangents…"
                        aria-label="Search tangents"
                        className="h-8 w-full rounded-lg border border-border-default bg-surface pl-8 pr-3 text-xs text-text-primary outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                      />
                    </div>
                  )}
                </div>

                <div className="min-h-0 flex-1 overflow-y-auto p-3">
                  {tangentsQuery.isPending && (
                    <p role="status" className="p-4 text-center text-sm text-text-muted">
                      Loading tangents…
                    </p>
                  )}

                  {tangentsQuery.isError && (
                    <div role="alert" className="p-4 text-sm text-text-secondary">
                      <p>Couldn’t load course tangents.</p>
                      <button
                        type="button"
                        onClick={() => void tangentsQuery.refetch()}
                        className="mt-2 text-accent underline"
                      >
                        Try again
                      </button>
                    </div>
                  )}

                  {tangentsQuery.isSuccess && filteredTangents.length === 0 && (
                    <div className="space-y-3 p-4 text-center text-xs leading-relaxed text-text-muted">
                      <p>
                        Highlight any passage in the study guide or click{' '}
                        <strong className="font-semibold text-text-secondary">
                          Start tangent
                        </strong>{' '}
                        at the end of any section to branch a side conversation.
                      </p>
                    </div>
                  )}

                  <div className="space-y-4">
                    {groupedModules.map((mod) => (
                      <div key={mod.moduleId} className="space-y-2">
                        <h3 className="px-1 text-xxs font-semibold uppercase tracking-wider text-accent">
                          {mod.moduleTitle}
                        </h3>

                        {mod.lessons.map((les) => (
                          <div key={les.lessonId} className="space-y-1.5">
                            <h4 className="px-1 text-xs font-medium text-text-muted">
                              {les.lessonTitle}
                            </h4>

                            <div className="space-y-2">
                              {les.tangents.map((t) => (
                                <CourseTangentCard
                                  key={t.conversationId}
                                  tangent={t}
                                  onOpen={() => openTangent(t.conversationId)}
                                />
                              ))}
                            </div>
                          </div>
                        ))}
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            )}
          </TangentDock>
        )}
      </div>
    </StudyTangentsContext.Provider>
  );
}

function CourseTangentCard({
  tangent,
  onOpen,
}: {
  tangent: LearningTangentDto;
  onOpen: () => void;
}) {
  const navigate = useAppNavigate();
  const setSelectedSpace = useOptionalConversationsStore((state) => state.setSelectedSpace);
  const selectConversation = useOptionalConversationsStore((state) => state.selectConversation);
  const renameConversation = useRenameConversation();
  const [renaming, setRenaming] = useState(false);
  const replies = Math.max(0, tangent.messageCount - tangent.contextMessageCount);
  const sectionLabel =
    tangent.sectionTitle ??
    (tangent.sectionIndex != null ? `Section ${tangent.sectionIndex + 1}` : 'Lesson overview');

  const handleOpenInChat = (event: React.MouseEvent) => {
    event.stopPropagation();
    setSelectedSpace?.(tangent.spaceId);
    void selectConversation?.(tangent.conversationId);
    navigate(`/chat?conversationId=${encodeURIComponent(tangent.conversationId)}`);
  };

  return (
    <div
      role="button"
      tabIndex={0}
      onClick={() => {
        if (!renaming) onOpen();
      }}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget || renaming) return;
        if (event.key === 'Enter' || event.key === ' ') {
          event.preventDefault();
          onOpen();
        }
      }}
      className="group relative flex flex-col rounded-xl border border-border-subtle bg-surface p-3 text-left transition-colors hover:border-border-strong focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
    >
      <div className="flex items-center justify-between gap-2">
        <span className="rounded-md bg-accent-muted px-2 py-0.5 text-xxs font-medium text-accent">
          {sectionLabel}
        </span>
        <div className="flex items-center gap-0.5">
          {!renaming && (
            <button
              type="button"
              aria-label={`Rename ${tangent.title}`}
              title="Rename tangent"
              onClick={(event) => {
                event.stopPropagation();
                setRenaming(true);
              }}
              className="rounded p-1 text-text-muted opacity-0 transition group-hover:opacity-100 group-focus-within:opacity-100 hover:text-text-primary focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Pencil className="h-3.5 w-3.5" />
            </button>
          )}
          <button
            type="button"
            aria-label={`Open ${tangent.title} in Chat`}
            title="Open in Chat"
            onClick={handleOpenInChat}
            className="rounded p-1 text-text-muted opacity-0 transition group-hover:opacity-100 group-focus-within:opacity-100 hover:text-text-primary focus-visible:opacity-100 focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <ExternalLink className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {renaming ? (
        <div className="mt-1.5">
          <InlineTitleEditor
            key={tangent.conversationId}
            value={tangent.title}
            ariaLabel={`Rename tangent: ${tangent.title}`}
            emptyMessage="Tangent title cannot be empty."
            saveLabel="Save tangent title"
            onSave={(nextTitle) => renameConversation(tangent.conversationId, nextTitle)}
            onCancel={() => setRenaming(false)}
          />
        </div>
      ) : (
        <h5 className="mt-1.5 line-clamp-1 font-sans text-sm font-medium text-text-primary">
          {tangent.title}
        </h5>
      )}

      <p className="mt-1 line-clamp-2 font-serif text-xs leading-relaxed text-text-muted">
        {tangent.selectedText}
      </p>

      <div className="mt-2.5 flex items-center justify-between text-xxs text-text-muted">
        <span>
          {replies} {replies === 1 ? 'reply' : 'replies'}
        </span>
        <span className="font-medium text-accent group-hover:underline">Open tangent →</span>
      </div>
    </div>
  );
}

export function ProgramTangentsTrigger() {
  const { tangents, openTangentsDrawer, closeTangentsDrawer, isPanelOpen } =
    useStudyTangentsContext();

  const handleClick = () => {
    if (isPanelOpen) {
      closeTangentsDrawer?.();
    } else {
      openTangentsDrawer();
    }
  };

  return (
    <button
      type="button"
      aria-expanded={isPanelOpen}
      aria-label="Course tangents"
      title="Explore side topics in tangents"
      onClick={handleClick}
      className={`inline-flex h-8 items-center gap-1.5 rounded-lg px-2 text-xs font-medium transition-colors focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring ${
        isPanelOpen
          ? 'bg-accent-muted text-accent'
          : 'text-text-secondary hover:bg-surface-raised hover:text-text-primary'
      }`}
    >
      <GitBranch className="h-3.5 w-3.5 text-accent" aria-hidden="true" />
      <span>Tangents</span>
      {tangents.length > 0 && (
        <span className="rounded-full bg-accent-muted px-1.5 text-xxs font-semibold tabular-nums text-accent">
          {tangents.length}
        </span>
      )}
    </button>
  );
}
