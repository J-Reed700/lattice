import { useEffect, useState, type ReactNode, type Ref } from 'react';

import { Check, ChevronDown, Maximize2, MessageSquarePlus, Minimize2, MoreHorizontal, Pencil, Trash2 } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { InlineTitleEditor } from '@/components/ui/InlineTitleEditor';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { cn } from '@/lib/utils';
import type { Conversation } from '@/types/conversation';

import { ChatPanel } from './ChatPanel';
import { DeleteConversationDialog } from './DeleteConversationDialog';
import { ScopedConversationProvider } from './tangents/TangentConversation';

export interface BoundChatThreads {
  threads: Pick<Conversation, 'id' | 'title' | 'updatedAt'>[];
  activeId: string | null;
  preparing: boolean;
  error: string | null;
  select: (id: string) => void;
  create: () => Promise<unknown>;
  rename: (id: string, title: string) => Promise<boolean>;
  remove: (id: string) => Promise<boolean>;
  retry: () => void;
}

export interface BoundChatColumnProps {
  threads: BoundChatThreads;
  /** Heading inside the thread switcher popover (e.g. "Threads in this folder"). */
  listHeading: string;
  /** Placeholder text while the first thread is opening. */
  openingLabel: string;
  /** Calm context-specific note shown when the bound thread has no messages yet. */
  emptyNote?: string;
  composerNotice?: ReactNode;
  composerChips?: ReactNode;
  /** Whether the chat column is expanded to fill the workspace. */
  expanded?: boolean;
  /** Toggles between wide-screen chat and the split view beside code. */
  onToggleExpand?: () => void;
  ref?: Ref<HTMLDivElement>;
}

function relativeDay(iso: string): string {
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return '';
  return date.toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
}

/**
 * Shared thread-bound chat column used by surfaces that host their own
 * conversations beside code (Explorer, Review). Renders the thread picker
 * header, new-thread / delete-conversation controls, scoped `ChatPanel`, and
 * loading / error fallback without touching `/chat`'s active conversation.
 */
export function BoundChatColumn({
  threads,
  listHeading,
  openingLabel,
  emptyNote,
  composerNotice,
  composerChips,
  expanded = false,
  onToggleExpand,
  ref,
}: BoundChatColumnProps) {
  const [open, setOpen] = useState(false);
  const [actionsOpen, setActionsOpen] = useState(false);
  const [renamingActive, setRenamingActive] = useState(false);
  const [renamingThreadId, setRenamingThreadId] = useState<string | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<{ id: string; title: string } | null>(null);
  const active = threads.threads.find((thread) => thread.id === threads.activeId);
  const requestedTangent = conversationUiStore((state) => state.requestedTangent);

  useEffect(() => {
    setRenamingActive(false);
  }, [threads.activeId]);

  useEffect(() => {
    if (!requestedTangent) return;
    if (threads.activeId === requestedTangent.parentId) return;
    if (!threads.threads.some((thread) => thread.id === requestedTangent.parentId)) return;
    threads.select(requestedTangent.parentId);
  }, [requestedTangent, threads]);

  return (
    <div ref={ref} className="flex h-full min-h-0 min-w-0 flex-col">
      <div className="flex h-11 shrink-0 items-center gap-1 border-b border-border-subtle bg-surface px-2.5">
        {renamingActive && active ? (
          <InlineTitleEditor
            key={active.id}
            value={active.title}
            ariaLabel={`Rename conversation: ${active.title}`}
            emptyMessage="Conversation title cannot be empty."
            saveLabel="Save conversation title"
            onSave={(nextTitle) => threads.rename(active.id, nextTitle)}
            onCancel={() => setRenamingActive(false)}
          />
        ) : (
          <div className="group flex min-w-0 flex-1 items-center gap-0.5">
            <Popover
              open={open}
              onOpenChange={(nextOpen) => {
                setOpen(nextOpen);
                if (!nextOpen) setRenamingThreadId(null);
              }}
            >
              <PopoverTrigger asChild>
                <button
                  type="button"
                  disabled={threads.threads.length === 0}
                  className="row-hover inline-flex h-7 max-w-full min-w-0 items-center gap-1.5 rounded-md px-2 text-left text-[13px] font-medium text-text-primary disabled:opacity-60"
                >
                  <span className="min-w-0 truncate">{active?.title ?? (threads.preparing ? 'Opening thread…' : 'No thread')}</span>
                  {threads.threads.length > 1 && (
                    <>
                      <span className="shrink-0 text-[11px] font-normal tabular-nums text-text-muted">{threads.threads.length}</span>
                      <ChevronDown className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
                    </>
                  )}
                </button>
              </PopoverTrigger>
              <PopoverContent align="start" className="max-h-80 w-72 overflow-y-auto p-1">
                <p className="px-2.5 pb-1 pt-1.5 text-[11px] font-medium uppercase tracking-[.08em] text-text-muted">
                  {listHeading}
                </p>
                {threads.threads.map((thread) =>
                  renamingThreadId === thread.id ? (
                    <div key={thread.id} className="px-2 py-1">
                      <InlineTitleEditor
                        key={thread.id}
                        value={thread.title}
                        ariaLabel={`Rename conversation: ${thread.title}`}
                        emptyMessage="Conversation title cannot be empty."
                        saveLabel="Save conversation title"
                        onSave={(nextTitle) => threads.rename(thread.id, nextTitle)}
                        onCancel={() => setRenamingThreadId(null)}
                      />
                    </div>
                  ) : (
                    <div key={thread.id} className="group flex items-center gap-0.5 rounded-md hover:bg-[hsl(var(--text-primary)/0.06)]">
                      <button
                        type="button"
                        onClick={() => {
                          setOpen(false);
                          threads.select(thread.id);
                        }}
                        className={cn(
                          'flex min-w-0 flex-1 items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-[13px] focus-visible:bg-[hsl(var(--text-primary)/0.06)] focus-visible:outline-hidden',
                          thread.id === threads.activeId ? 'text-text-primary' : 'text-text-secondary',
                        )}
                      >
                        <Check
                          className={cn('h-3.5 w-3.5 shrink-0 text-accent', thread.id !== threads.activeId && 'invisible')}
                          strokeWidth={2}
                          aria-hidden="true"
                        />
                        <span className="min-w-0 flex-1 truncate">{thread.title}</span>
                        <span className="shrink-0 text-[11px] text-text-muted">{relativeDay(thread.updatedAt)}</span>
                      </button>
                      <IconButton
                        label="Rename thread"
                        onClick={(event) => {
                          event.stopPropagation();
                          setRenamingThreadId(thread.id);
                        }}
                        className="mr-0.5 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                      >
                        <Pencil />
                      </IconButton>
                    </div>
                  ),
                )}
              </PopoverContent>
            </Popover>
            {threads.threads.length <= 1 && active && !open && (
              <IconButton
                label="Rename thread"
                onClick={() => setRenamingActive(true)}
                className="opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
              >
                <Pencil />
              </IconButton>
            )}
          </div>
        )}
        <IconButton label="New thread" onClick={() => void threads.create()} disabled={threads.preparing}>
          <MessageSquarePlus />
        </IconButton>
        <Popover open={actionsOpen} onOpenChange={setActionsOpen}>
          <PopoverTrigger asChild>
            <IconButton label="Conversation actions" disabled={!active}>
              <MoreHorizontal />
            </IconButton>
          </PopoverTrigger>
          <PopoverContent align="end" className="w-56 p-1.5">
            <button
              type="button"
              className="flex w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left text-ui text-text-primary transition-colors hover:bg-[hsl(var(--text-primary)/0.06)] focus-visible:bg-[hsl(var(--text-primary)/0.06)] focus-visible:outline-hidden"
              onClick={() => {
                setActionsOpen(false);
                if (active) setRenamingActive(true);
              }}
            >
              <Pencil className="h-4 w-4 text-text-muted" />
              Rename
            </button>
            <div className="my-1 h-px bg-border-subtle" />
            <button
              type="button"
              className="flex w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left text-ui text-danger-fg transition-colors hover:bg-danger-muted focus-visible:bg-danger-muted focus-visible:outline-hidden"
              onClick={() => {
                setActionsOpen(false);
                if (active) setDeleteTarget({ id: active.id, title: active.title });
              }}
            >
              <Trash2 className="h-4 w-4" />
              Delete conversation…
            </button>
          </PopoverContent>
        </Popover>
        {onToggleExpand && (
          <>
            <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-subtle" />
            <IconButton label={expanded ? 'Restore chat width' : 'Expand chat'} active={expanded} onClick={onToggleExpand}>
              {expanded ? <Minimize2 /> : <Maximize2 />}
            </IconButton>
          </>
        )}
      </div>
      {threads.activeId ? (
        <ScopedConversationProvider conversationId={threads.activeId}>
          <ChatPanel startersNote={emptyNote} composerNotice={composerNotice} composerChips={composerChips} />
        </ScopedConversationProvider>
      ) : (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 text-center">
          {threads.error ? (
            <>
              <p role="alert" className="max-w-xs text-sm text-text-secondary">
                {threads.error}
              </p>
              <button
                type="button"
                onClick={threads.retry}
                className="rounded-md border border-border-subtle px-3 py-1.5 text-[13px] text-text-primary hover:bg-[hsl(var(--text-primary)/0.05)]"
              >
                Try again
              </button>
            </>
          ) : (
            <p className="text-sm text-text-muted">{openingLabel}</p>
          )}
        </div>
      )}
      {deleteTarget && (
        <DeleteConversationDialog conversation={deleteTarget} onDelete={threads.remove} onClose={() => setDeleteTarget(null)} />
      )}
    </div>
  );
}
