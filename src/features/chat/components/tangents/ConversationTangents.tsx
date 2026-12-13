import { useCallback, useEffect, useMemo, useRef, useState, type ComponentType, type ReactNode } from 'react';

import { ArrowLeft, GitBranch, Loader2, Pencil, X } from 'lucide-react';

import { IconButton } from '@/components/ui/IconButton';
import { InlineTitleEditor } from '@/components/ui/InlineTitleEditor';
import type { ChatPanelProps } from '@/features/chat/components/ChatPanel';
import { useConversationTangentsQuery, useCreateTangentMutation } from '@/features/chat/hooks/useConversationTangents';
import { useRenameConversation } from '@/features/chat/hooks/useRenameConversation';
import { conversationUiStore, useConversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { CitationVisibilityToggle } from '@/features/reading/components/CitationVisibilityToggle';
import { cn } from '@/lib/utils';
import { toast } from '@/stores/toastStore';
import { quotedLines } from '@/utils/codeRange';

import { TangentDock, TangentExpandButton } from './TangentDock';
import { TangentPanel } from './TangentPanel';
import { TangentSelectionContext, type TangentSelectionData } from './TangentSelection';

import './tangents.css';

/** Mounted once in ChatPanel, so Chat and Explorer share the whole feature. */
export function ConversationTangents({ conversationId, conversationTitle, chat, children }: {
  conversationId: string;
  /** Optional active conversation title to show and rename in the main chat bar (e.g. in `/chat`). */
  conversationTitle?: string;
  /** The chat a tangent opens. ChatPanel hands itself down, so this folder never imports it. */
  chat: ComponentType<ChatPanelProps>;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  const [renamingConversation, setRenamingConversation] = useState(false);
  const [renamingSelected, setRenamingSelected] = useState(false);
  const [renamingListId, setRenamingListId] = useState<string | null>(null);
  const creatingRef = useRef(false);
  const renameConversation = useRenameConversation();
  const requestedTangent = useConversationUiStore(state => state.requestedTangent);
  useEffect(() => {
    if (requestedTangent?.parentId !== conversationId) return;
    setSelectedId(requestedTangent.tangentId);
    setOpen(true);
    conversationUiStore.setState({ requestedTangent: null });
  }, [conversationId, requestedTangent]);
  useEffect(() => {
    setRenamingSelected(false);
  }, [selectedId]);
  const toggleRef = useRef<HTMLButtonElement>(null);
  const tangents = useConversationTangentsQuery(conversationId);
  const { mutateAsync: createTangent } = useCreateTangentMutation(conversationId);
  const selected = tangents.data?.find(item => item.conversationId === selectedId);
  const close = () => { setOpen(false); setRenamingSelected(false); setRenamingListId(null); toggleRef.current?.focus(); };

  const create = useCallback((selection: TangentSelectionData) => {
    if (creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    void (async () => {
      try {
        const tangent = await createTangent(selection);
        setSelectedId(tangent.conversationId);
        setOpen(true);
      } catch (error) {
        toast.error("Couldn't start the tangent", { message: error instanceof Error ? error.message : String(error) });
      } finally {
        creatingRef.current = false;
        setCreating(false);
      }
    })();
  }, [createTangent]);
  const context = useMemo(() => ({ create, creating }), [create, creating]);

  return (
    <TangentSelectionContext.Provider value={context}>
      <div className="conversation-with-tangents">
        <div className="tangent-main">
          <div className="flex h-9 shrink-0 items-center justify-between gap-2 border-b border-border-subtle bg-surface/40 px-3">
            {conversationTitle !== undefined ? (
              <div className="group flex min-w-0 flex-1 items-center gap-1">
                {renamingConversation ? (
                  <InlineTitleEditor
                    key={conversationId}
                    value={conversationTitle}
                    ariaLabel={`Rename conversation: ${conversationTitle}`}
                    emptyMessage="Conversation title cannot be empty."
                    saveLabel="Save conversation title"
                    onSave={(nextTitle) => renameConversation(conversationId, nextTitle)}
                    onCancel={() => setRenamingConversation(false)}
                    className="max-w-sm"
                  />
                ) : (
                  <>
                    <span
                      onDoubleClick={() => setRenamingConversation(true)}
                      title={conversationTitle}
                      className="min-w-0 truncate text-[13px] font-medium text-text-primary"
                    >
                      {conversationTitle}
                    </span>
                    <IconButton
                      label="Rename conversation"
                      onClick={() => setRenamingConversation(true)}
                      className="opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                    >
                      <Pencil />
                    </IconButton>
                  </>
                )}
              </div>
            ) : (
              <span className="flex-1" aria-hidden="true" />
            )}
            <div className="flex shrink-0 items-center gap-1">
              <CitationVisibilityToggle />
              <span aria-hidden="true" className="h-3.5 w-px shrink-0 bg-border-subtle" />
              <button
                ref={toggleRef}
                type="button"
                aria-expanded={open}
                aria-controls={`tangents-${conversationId}`}
                title="Explore an idea alongside this conversation"
                onClick={() => { if (open) close(); else setOpen(true); }}
                className={cn(
                  'pressable inline-flex h-7 shrink-0 items-center gap-1.5 whitespace-nowrap rounded-md border px-2.5 text-xs font-medium transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                  open
                    ? 'border-accent/30 bg-accent-muted text-accent'
                    : 'border-transparent text-text-secondary hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary',
                )}
              >
                {creating ? <Loader2 className="h-3.5 w-3.5 animate-spin" aria-hidden="true" /> : <GitBranch className="h-3.5 w-3.5" aria-hidden="true" />}
                Tangents{tangents.data?.length ? ` · ${tangents.data.length}` : ''}
              </button>
            </div>
          </div>
          {children}
        </div>
        {open && <TangentDock id={`tangents-${conversationId}`} label="Tangents" onClose={close}>
          <header className="flex h-11 shrink-0 items-center gap-1.5 border-b border-border-subtle px-3">
            {selected && <IconButton label="All tangents" onClick={() => setSelectedId(null)}><ArrowLeft /></IconButton>}
            <GitBranch className="h-4 w-4 shrink-0 text-accent" aria-hidden="true" />
            {selected && renamingSelected ? (
              <InlineTitleEditor
                key={selected.conversationId}
                value={selected.title}
                ariaLabel={`Rename tangent: ${selected.title}`}
                emptyMessage="Tangent title cannot be empty."
                saveLabel="Save tangent title"
                onSave={(nextTitle) => renameConversation(selected.conversationId, nextTitle)}
                onCancel={() => setRenamingSelected(false)}
              />
            ) : (
              <h2
                onDoubleClick={selected ? () => setRenamingSelected(true) : undefined}
                title={selected ? selected.title : undefined}
                className="min-w-0 flex-1 truncate text-sm font-medium"
              >
                {selected ? selected.title : 'Tangents'}
              </h2>
            )}
            {selected && !renamingSelected && (
              <IconButton label="Rename tangent" onClick={() => setRenamingSelected(true)}>
                <Pencil />
              </IconButton>
            )}
            <CitationVisibilityToggle compact />
            <TangentExpandButton />
            <IconButton label="Close tangents" onClick={close}><X /></IconButton>
          </header>
          {selected ? <TangentPanel key={selected.conversationId} tangent={selected} chat={chat}
            onPromoted={() => { setSelectedId(null); close(); }} /> : (
            <div className="min-h-0 flex-1 overflow-y-auto p-4">
              {tangents.isPending && <p role="status" className="text-sm text-text-muted">Loading tangents…</p>}
              {tangents.isError && <div role="alert" className="text-sm"><p>Couldn’t load tangents.</p><button type="button" className="mt-2 text-accent" onClick={() => void tangents.refetch()}>Try again</button></div>}
              {tangents.isSuccess && tangents.data.length === 0 && <div className="space-y-3 text-sm leading-relaxed text-text-muted">
                <p>Explore an idea without losing your place. Tangents stay here with this conversation.</p>
                <p>Choose <strong className="font-medium text-text-secondary">Tangent</strong> below any reply, or highlight a passage and choose <strong className="font-medium text-text-secondary">Ask in a tangent</strong>.</p>
              </div>}
              <div className="space-y-2">{tangents.data?.map(tangent => (
                <div
                  key={tangent.conversationId}
                  className="group relative rounded-lg border border-border-subtle transition-colors hover:bg-surface"
                >
                  {renamingListId === tangent.conversationId ? (
                    <div className="p-3">
                      <InlineTitleEditor
                        key={tangent.conversationId}
                        value={tangent.title}
                        ariaLabel={`Rename tangent: ${tangent.title}`}
                        emptyMessage="Tangent title cannot be empty."
                        saveLabel="Save tangent title"
                        onSave={(nextTitle) => renameConversation(tangent.conversationId, nextTitle)}
                        onCancel={() => setRenamingListId(null)}
                      />
                    </div>
                  ) : (
                    <>
                      <button
                        type="button"
                        className="w-full rounded-lg p-3 pr-10 text-left focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
                        onClick={() => setSelectedId(tangent.conversationId)}
                      >
                        <span className="block truncate text-sm font-medium">{tangent.title}</span>
                        {tangent.code
                          ? <span className="mt-1 line-clamp-2 whitespace-pre-wrap font-mono text-[11.5px] leading-relaxed text-text-muted">{quotedLines(tangent.code.excerpt)}</span>
                          : <span className="mt-1 line-clamp-2 text-xs leading-relaxed text-text-muted">{tangent.selectedText}</span>}
                      </button>
                      <IconButton
                        label="Rename tangent"
                        onClick={(event) => {
                          event.stopPropagation();
                          setRenamingListId(tangent.conversationId);
                        }}
                        className="absolute right-2 top-2 opacity-0 transition-opacity group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100"
                      >
                        <Pencil />
                      </IconButton>
                    </>
                  )}
                </div>
              ))}</div>
            </div>
          )}
        </TangentDock>}
      </div>
    </TangentSelectionContext.Provider>
  );
}
