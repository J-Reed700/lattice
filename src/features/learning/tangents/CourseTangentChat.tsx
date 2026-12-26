import { useRef, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { ArrowLeft, ExternalLink, GitBranch, Pencil, Trash2, X } from 'lucide-react';

import { ConfirmDialog } from '@/components/ConfirmDialog';
import { IconButton } from '@/components/ui/IconButton';
import { InlineTitleEditor } from '@/components/ui/InlineTitleEditor';
import { useRenameConversation } from '@/features/chat';
import { ChatPanel } from '@/features/chat/components/ChatPanel';
import { TangentConversation } from '@/features/chat/components/tangents/TangentConversation';
import { TangentExpandButton } from '@/features/chat/components/tangents/TangentDock';
import { conversationUiStore } from '@/features/chat/stores/conversationUiStore';
import { invalidateLearningTangents } from '@/features/learning/api/learningInvalidation';
import { CitationVisibilityToggle } from '@/features/reading/components/CitationVisibilityToggle';
import { useAppNavigate } from '@/hooks/useAppNavigate';
import type { LearningTangentDto } from '@/lib/bindings';
import { useConversationsStore } from '@/shared/conversations/conversationsStore';
import { toast } from '@/stores/toastStore';

const STARTER_PROMPTS = [
  'Explain this intuitively',
  'Give me a concrete example',
  'How does this connect to the module goal?',
];
const STARTERS_NOTE = 'Ask a question or explore a side-topic about this study guide passage.';

export interface CourseTangentChatProps {
  tangent: LearningTangentDto;
  currentModuleId?: string | null;
  currentLessonId?: string | null;
  onBackToList: () => void;
  onClose: () => void;
  onJumpToLesson?: (moduleId: string, lessonId: string) => void;
}

export function CourseTangentChat({
  tangent,
  currentModuleId,
  currentLessonId,
  onBackToList,
  onClose,
  onJumpToLesson,
}: CourseTangentChatProps) {
  const id = tangent.conversationId;
  const navigate = useAppNavigate();
  const isSending = useConversationsStore((state) => state.inFlightGenerations.has(id));
  const setSelectedSpace = useConversationsStore((state) => state.setSelectedSpace);
  const selectConversation = useConversationsStore((state) => state.selectConversation);
  const deleteConversation = useConversationsStore((state) => state.deleteConversation);
  const queryClient = useQueryClient();
  const renameConversation = useRenameConversation();
  const [mutating, setMutating] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [confirmingDelete, setConfirmingDelete] = useState(false);
  const deletePendingRef = useRef(false);

  const handleOpenInChat = async () => {
    try {
      setSelectedSpace(tangent.spaceId);
      await selectConversation(tangent.conversationId);
      navigate(`/chat?conversationId=${encodeURIComponent(tangent.conversationId)}`);
    } catch (error) {
      toast.error("Couldn't open in chat", {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  const requestDelete = () => {
    if (isSending || mutating || deletePendingRef.current) return;
    setConfirmingDelete(true);
  };

  const handleDelete = async () => {
    if (isSending || deletePendingRef.current) return;
    deletePendingRef.current = true;
    setMutating(true);
    try {
      const deleted = await deleteConversation(id);
      // The tangent is mounted here, so its failure is filed under it. The global error is someone else's.
      if (!deleted) throw new Error(conversationUiStore.getState().scopedErrors.get(id) ?? 'Please try again.');
      void invalidateLearningTangents(queryClient, tangent.programId);
      toast.success('Tangent deleted');
      onBackToList();
    } catch (error) {
      toast.error("Couldn't delete the tangent", {
        message: error instanceof Error ? error.message : String(error),
      });
    } finally {
      deletePendingRef.current = false;
      setMutating(false);
    }
  };

  const isDifferentLesson = Boolean(
    onJumpToLesson &&
      (tangent.moduleId !== currentModuleId || tangent.lessonId !== currentLessonId),
  );

  const breadcrumb = `${tangent.moduleTitle} › ${tangent.lessonTitle}${
    tangent.sectionTitle ? ` › ${tangent.sectionTitle}` : ''
  }`;

  return (
    <div className="flex h-full min-h-0 flex-1 flex-col bg-surface">
      <header className="tangent-panel-header flex h-12 shrink-0 items-center gap-1.5 border-b border-border-subtle px-3">
        <IconButton label="All course tangents" onClick={onBackToList}>
          <ArrowLeft className="h-4 w-4" />
        </IconButton>
        {renaming ? (
          <InlineTitleEditor
            key={id}
            value={tangent.title}
            ariaLabel={`Rename tangent: ${tangent.title}`}
            emptyMessage="Tangent title cannot be empty."
            saveLabel="Save tangent title"
            onSave={(nextTitle) => renameConversation(id, nextTitle)}
            onCancel={() => setRenaming(false)}
          />
        ) : (
          <div className="min-w-0 flex-1">
            <div className="flex items-center gap-1.5 text-xs font-medium text-text-primary">
              <GitBranch className="h-3.5 w-3.5 text-accent shrink-0" aria-hidden="true" />
              <span
                onDoubleClick={() => setRenaming(true)}
                title={tangent.title}
                className="truncate"
              >
                {tangent.title}
              </span>
            </div>
            <p className="truncate text-xxs text-text-muted">
              {tangent.programTitle} · {tangent.moduleTitle} · {tangent.sectionTitle ?? tangent.lessonTitle}
            </p>
          </div>
        )}
        {!renaming && (
          <IconButton label="Rename tangent" onClick={() => setRenaming(true)}>
            <Pencil className="h-4 w-4" />
          </IconButton>
        )}
        <CitationVisibilityToggle compact className="h-8 min-h-8 w-8 justify-center px-0" />
        <IconButton label="Open in full Chat" onClick={() => void handleOpenInChat()}>
          <ExternalLink className="h-4 w-4" />
        </IconButton>
        <TangentExpandButton />
        <IconButton label="Close tangents drawer" onClick={onClose}>
          <X className="h-4 w-4" />
        </IconButton>
      </header>

      <div className="tangent-starting-point shrink-0 border-b border-border-subtle bg-surface-sunken/40 px-3.5 py-2.5">
        <div className="flex items-center justify-between gap-2">
          <span className="truncate text-xxs font-medium text-text-muted">
            {breadcrumb}
          </span>
          <div className="flex shrink-0 items-center gap-2">
            {isDifferentLesson && (
              <button
                type="button"
                onClick={() => onJumpToLesson?.(tangent.moduleId, tangent.lessonId)}
                className="text-xxs font-medium text-accent hover:underline"
              >
                Jump to lesson
              </button>
            )}
            <button
              type="button"
              onClick={() => void handleOpenInChat()}
              className="inline-flex items-center gap-1 text-xxs text-text-muted transition-colors hover:text-text-primary"
            >
              <ExternalLink className="h-3 w-3" />
              Open in Chat
            </button>
            <IconButton
              label="Delete tangent"
              disabled={isSending || mutating}
              onClick={requestDelete}
              className="h-6 w-6"
            >
              <Trash2 className="h-3.5 w-3.5" />
            </IconButton>
          </div>
        </div>
        <blockquote className="tangent-starting-point-quote mt-1.5 max-h-24 overflow-y-auto whitespace-pre-wrap wrap-break-word border-l-2 border-accent/60 pl-3 font-serif text-xs leading-relaxed text-text-secondary">
          {tangent.selectedText}
        </blockquote>
      </div>

      <TangentConversation conversationId={id} inheritedCount={Math.max(1, tangent.contextMessageCount)}>
        <ChatPanel embedded showErrorBanner autoFocus starters={STARTER_PROMPTS} startersNote={STARTERS_NOTE} />
      </TangentConversation>

      <ConfirmDialog
        isOpen={confirmingDelete}
        variant="danger"
        title="Delete tangent?"
        message="Delete this tangent and its messages? This can’t be undone."
        confirmLabel="Delete"
        confirmDisabled={isSending}
        onConfirm={handleDelete}
        onCancel={() => setConfirmingDelete(false)}
      />
    </div>
  );
}
