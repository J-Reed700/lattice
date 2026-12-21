import { useEffect, useState } from 'react';

import { BookOpen, ChevronDown, Maximize2, MessageSquarePlus, Minimize2, Pencil, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { IconButton } from '@/components/ui/IconButton';
import { InlineTitleEditor } from '@/components/ui/InlineTitleEditor';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { ChatPanel } from '@/features/chat/components/ChatPanel';
import { DeleteConversationDialog } from '@/features/chat/components/DeleteConversationDialog';
import { ScopedConversationProvider } from '@/features/chat/components/tangents/TangentConversation';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import type { LearningLessonDto, LearningProgramDto } from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { useTutorChats } from './useTutorChats';

/**
 * What the starter prompts name. A chat tied to a lesson names that lesson, or
 * the course when the lesson is gone. Any other chat, or none, names the lesson
 * the workspace is on, or the course.
 */
function starterTopic(program: LearningProgramDto, chatLessonId: string | null | undefined, workspaceLesson?: LearningLessonDto): string {
  if (chatLessonId) {
    const chatLesson = program.modules.flatMap((module) => module.lessons).find((item) => item.id === chatLessonId);
    return chatLesson?.title ?? program.summary.title;
  }
  return workspaceLesson?.title ?? program.summary.title;
}

/**
 * The Tutor tab: the course's tutor chats beside the shared chat, which brings
 * everything a chat has here.
 */
export function TutorPanel({ program, lesson, onActiveChatChange, expanded, onToggleExpand }: {
  program: LearningProgramDto;
  /** The lesson the workspace is on: a new chat can start from it. */
  lesson?: LearningLessonDto;
  onActiveChatChange?: (chatId: string | null) => void;
  /** Whether the tutor chat is expanded to fill the Studio workspace. */
  expanded?: boolean;
  onToggleExpand?: () => void;
}) {
  const programId = program.summary.id;
  const chats = useTutorChats(programId, program.summary.title);
  const [deleteTarget, setDeleteTarget] = useState<{ id: string; title: string } | null>(null);
  const [renamingChatId, setRenamingChatId] = useState<string | null>(null);
  const [renamingHeader, setRenamingHeader] = useState(false);
  const [switcherOpen, setSwitcherOpen] = useState(false);
  const [uncontrolledExpanded, setUncontrolledExpanded] = useState(false);
  const isExpanded = expanded ?? uncontrolledExpanded;
  const toggleExpand = onToggleExpand ?? (() => setUncontrolledExpanded((value) => !value));
  const activeId = chats.active?.id ?? null;

  useEffect(() => {
    onActiveChatChange?.(activeId);
    setRenamingHeader(false);
  }, [activeId, onActiveChatChange]);

  useEffect(() => {
    if (!isExpanded) setSwitcherOpen(false);
  }, [isExpanded]);

  // A tangent opened from another screen belongs to one of these chats: showing
  // that chat mounts the tangents beside it, which then open this one.
  const requestedParentId = conversationUiStore((state) => state.requestedTangent?.parentId ?? null);
  const requestedChat = chats.chats.find((chat) => chat.id === requestedParentId);
  const { select } = chats;
  useEffect(() => {
    if (requestedChat) select(requestedChat.id);
  }, [requestedChat, select]);

  const starterTarget = starterTopic(program, chats.active?.lessonId, lesson);

  return (
    <div
      data-expanded={isExpanded || undefined}
      className={
        isExpanded
          ? 'flex min-h-0 flex-1 flex-col'
          : 'mt-3 grid h-[calc(100dvh-13.5rem)] min-h-[26rem] grid-cols-[14rem_minmax(0,1fr)] gap-3'
      }
    >
      {/* Hidden, not unmounted, in wide screen so scroll position and dialogs stay intact. */}
      <aside
        aria-label="Tutor chats"
        className={isExpanded ? 'hidden' : 'flex min-h-0 flex-col rounded-xl border border-border-subtle bg-surface-sunken/70'}
      >
        <div className="flex h-10 shrink-0 items-center justify-between gap-1 border-b border-border-subtle px-3">
          <h3 className="text-xs font-semibold tracking-tight text-text-primary">Tutor chats</h3>
          <div className="flex items-center gap-0.5">
            {lesson && chats.chats.length > 0 && (
              <IconButton label="Start a course-wide tutor chat" disabled={chats.creating} onClick={() => void chats.create()}>
                <BookOpen />
              </IconButton>
            )}
            <IconButton label="New tutor chat" disabled={chats.creating} onClick={() => void chats.create(lesson ? { id: lesson.id, title: lesson.title } : undefined)}>
              <MessageSquarePlus />
            </IconButton>
          </div>
        </div>
        {chats.chats.length === 0 ? (
          <div className="flex flex-1 items-start px-3 py-4">
            <p className="text-xs leading-5 text-text-muted">
              No conversations yet. Start a thread for this lesson or across the course.
            </p>
          </div>
        ) : (
          <ul className="min-h-0 flex-1 space-y-0.5 overflow-y-auto p-1.5">
            {chats.chats.map((chat) => (
              <li key={chat.id} className="group flex items-center gap-0.5">
                {renamingChatId === chat.id ? (
                  <InlineTitleEditor
                    key={chat.id}
                    value={chat.title}
                    ariaLabel={`Rename conversation: ${chat.title}`}
                    emptyMessage="Conversation title cannot be empty."
                    saveLabel="Save conversation title"
                    onSave={(nextTitle) => chats.rename(chat.id, nextTitle)}
                    onCancel={() => setRenamingChatId(null)}
                  />
                ) : (
                  <>
                    <button
                      type="button"
                      aria-current={chat.id === activeId ? 'true' : undefined}
                      onClick={() => chats.select(chat.id)}
                      onDoubleClick={() => setRenamingChatId(chat.id)}
                      title={chat.title}
                      className={cn(
                        'min-w-0 flex-1 truncate rounded-lg px-2.5 py-1.5 text-left text-[13px] transition-colors',
                        chat.id === activeId
                          ? 'bg-surface font-medium text-text-primary shadow-2xs ring-1 ring-border-subtle'
                          : 'text-text-secondary hover:bg-surface-raised/60 hover:text-text-primary',
                      )}
                    >
                      {chat.title}
                    </button>
                    <IconButton
                      label={`Rename ${chat.title}`}
                      onClick={() => setRenamingChatId(chat.id)}
                      className="opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                    >
                      <Pencil />
                    </IconButton>
                    <IconButton
                      label={`Delete ${chat.title}`}
                      onClick={() => setDeleteTarget({ id: chat.id, title: chat.title })}
                      className="opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                    >
                      <Trash2 />
                    </IconButton>
                  </>
                )}
              </li>
            ))}
          </ul>
        )}
      </aside>
      <div
        className={
          isExpanded
            ? 'flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-surface'
            : 'flex min-h-0 min-w-0 flex-col overflow-hidden rounded-xl border border-border-subtle bg-surface shadow-2xs'
        }
      >
        <div className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-border-subtle bg-surface px-3">
          {renamingHeader && chats.active ? (
            <InlineTitleEditor
              key={chats.active.id}
              value={chats.active.title}
              ariaLabel={`Rename conversation: ${chats.active.title}`}
              emptyMessage="Conversation title cannot be empty."
              saveLabel="Save conversation title"
              onSave={(nextTitle) => chats.rename(chats.active!.id, nextTitle)}
              onCancel={() => setRenamingHeader(false)}
            />
          ) : isExpanded && chats.chats.length > 1 ? (
            <div className="min-w-0 flex-1">
              <Popover open={switcherOpen} onOpenChange={setSwitcherOpen}>
                <PopoverTrigger asChild>
                  <button
                    type="button"
                    aria-label="Switch tutor chat"
                    title={chats.active?.title}
                    className="inline-flex max-w-full items-center gap-1.5 rounded-md px-1.5 py-1 text-left text-[13px] font-medium text-text-primary transition-colors hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <span className="truncate">{chats.active?.title ?? 'Tutor chat'}</span>
                    <ChevronDown className="h-3.5 w-3.5 shrink-0 text-text-muted" aria-hidden="true" />
                  </button>
                </PopoverTrigger>
                <PopoverContent align="start" className="w-64 p-1.5">
                  <div className="max-h-64 space-y-0.5 overflow-y-auto">
                    {chats.chats.map((chat) => (
                      <button
                        key={chat.id}
                        type="button"
                        aria-current={chat.id === activeId ? 'true' : undefined}
                        onClick={() => {
                          chats.select(chat.id);
                          setSwitcherOpen(false);
                        }}
                        className={cn(
                          'flex w-full items-center truncate rounded-lg px-2.5 py-1.5 text-left text-xs transition-colors',
                          chat.id === activeId
                            ? 'bg-accent-muted font-medium text-accent'
                            : 'text-text-secondary hover:bg-surface-raised hover:text-text-primary',
                        )}
                      >
                        <span className="truncate">{chat.title}</span>
                      </button>
                    ))}
                  </div>
                </PopoverContent>
              </Popover>
            </div>
          ) : (
            <span
              onDoubleClick={() => {
                if (chats.active) setRenamingHeader(true);
              }}
              title={chats.active?.title}
              className="min-w-0 flex-1 truncate text-[13px] font-medium text-text-primary"
            >
              {chats.active?.title ?? 'Tutor chat'}
            </span>
          )}
          <div className="flex shrink-0 items-center gap-0.5">
            {chats.active && !renamingHeader && (
              <IconButton label="Rename tutor chat" onClick={() => setRenamingHeader(true)}>
                <Pencil />
              </IconButton>
            )}
            <IconButton label={isExpanded ? 'Restore chat width' : 'Expand chat'} active={isExpanded} onClick={toggleExpand}>
              {isExpanded ? <Minimize2 /> : <Maximize2 />}
            </IconButton>
          </div>
        </div>
        {chats.error && <p role="alert" className="border-b border-border-subtle px-4 py-2 text-sm text-danger-fg">{chats.error}</p>}
        {chats.active ? (
          <ScopedConversationProvider conversationId={chats.active.id}>
            <ChatPanel starters={[`Teach me ${starterTarget}`, 'Quiz me on what is due', 'What should I work on next?']} />
          </ScopedConversationProvider>
        ) : (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
            <p className="max-w-sm text-sm text-text-secondary">A tutor teaches from this course’s sources, cites them, and works your reviews into the conversation.</p>
            <div className="flex flex-wrap justify-center gap-2">
              {lesson && <Button type="button" variant="default" disabled={chats.creating} onClick={() => void chats.create({ id: lesson.id, title: lesson.title })}>Start on {lesson.title}</Button>}
              <Button type="button" variant={lesson ? 'outline' : 'default'} disabled={chats.creating} onClick={() => void chats.create()}>Start a tutor chat</Button>
            </div>
          </div>
        )}
      </div>
      {deleteTarget && (
        <DeleteConversationDialog
          conversation={deleteTarget}
          onDelete={chats.remove}
          onClose={() => setDeleteTarget(null)}
        />
      )}
    </div>
  );
}
