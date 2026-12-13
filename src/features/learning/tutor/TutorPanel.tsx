import { useEffect, useState } from 'react';

import { BookOpen, MessageSquarePlus, Pencil, Trash2 } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { IconButton } from '@/components/ui/IconButton';
import { InlineTitleEditor } from '@/components/ui/InlineTitleEditor';
import { ChatExpandButton } from '@/features/chat/components/ChatExpandButton';
import { ChatPanel } from '@/features/chat/components/ChatPanel';
import { DeleteConversationDialog } from '@/features/chat/components/DeleteConversationDialog';
import { ScopedConversationProvider } from '@/features/chat/components/tangents/TangentConversation';
import {
  DEFAULT_CHAT_EXPAND_STAGE,
  cycleChatExpandStage,
  isChatExpanded,
  isChatWidescreen,
  type ChatExpandStage,
} from '@/features/chat/model/chatExpand';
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
export function TutorPanel({ program, lesson, onActiveChatChange, expandStage, onCycleExpand }: {
  program: LearningProgramDto;
  /** The lesson the workspace is on: a new chat can start from it. */
  lesson?: LearningLessonDto;
  onActiveChatChange?: (chatId: string | null) => void;
  /** Current width stage of the tutor chat (`compact`, `half`, or `wide`). */
  expandStage?: ChatExpandStage;
  /** Advances the tutor chat width stage (`compact` -> `half` -> `wide` -> `compact`). */
  onCycleExpand?: () => void;
}) {
  const programId = program.summary.id;
  const chats = useTutorChats(programId, program.summary.title);
  const [deleteTarget, setDeleteTarget] = useState<{ id: string; title: string } | null>(null);
  const [renamingChatId, setRenamingChatId] = useState<string | null>(null);
  const [renamingHeader, setRenamingHeader] = useState(false);
  const [uncontrolledStage, setUncontrolledStage] = useState<ChatExpandStage>(DEFAULT_CHAT_EXPAND_STAGE);
  const stage = expandStage ?? uncontrolledStage;
  const cycleExpand = onCycleExpand ?? (() => setUncontrolledStage(cycleChatExpandStage));
  const isExpanded = isChatExpanded(stage);
  const isWide = isChatWidescreen(stage);
  const activeId = chats.active?.id ?? null;

  useEffect(() => {
    onActiveChatChange?.(activeId);
    setRenamingHeader(false);
  }, [activeId, onActiveChatChange]);

  const starterTarget = starterTopic(program, chats.active?.lessonId, lesson);

  return (
    <div
      data-expand-stage={stage}
      data-expanded={isExpanded ? 'true' : undefined}
      className={
        isWide
          ? 'flex min-h-0 flex-1 flex-col'
          : stage === 'half'
            ? 'mt-3 flex h-[calc(100vh-12rem)] min-h-[30rem] min-w-0 flex-col'
            : 'mt-4 grid h-[calc(100vh-14rem)] min-h-[28rem] min-w-0 grid-cols-[14rem_minmax(0,1fr)] gap-3'
      }
    >
      {/* Hidden, not unmounted, when expanded so scroll position and dialogs stay intact. */}
      <aside
        aria-label="Tutor chats"
        className={isExpanded ? 'hidden' : 'flex min-h-0 flex-col rounded-xl border border-border-subtle bg-surface-sunken/70'}
      >
        <div className="flex items-center justify-between gap-1 border-b border-border-subtle px-3 py-2">
          <h3 className="text-sm font-semibold text-text-primary">Tutor chats</h3>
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
                        ? 'bg-surface font-medium text-text-primary shadow-sm ring-1 ring-border-subtle'
                        : 'text-text-secondary hover:bg-[hsl(var(--text-primary)/0.045)] hover:text-text-primary',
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
      </aside>
      <div
        className={
          isWide
            ? 'flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden bg-surface'
            : 'flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden rounded-xl border border-border-subtle bg-surface shadow-sm'
        }
      >
        <div className="flex h-11 shrink-0 items-center justify-between gap-2 border-b border-border-subtle bg-chrome px-3">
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
            <ChatExpandButton stage={stage} onCycle={cycleExpand} />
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
