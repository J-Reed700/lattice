import { useCallback, useState } from 'react';

import { useQueryClient } from '@tanstack/react-query';
import { ChevronDown, ChevronUp, GitBranch, PanelRightOpen, Pencil, X } from 'lucide-react';

import { CodeExcerpt } from '@/components/CodeExcerpt';
import { IconButton } from '@/components/ui/IconButton';
import { InlineTitleEditor } from '@/components/ui/InlineTitleEditor';
import { ChatPanel, conversationUiStore, TangentConversation, useRenameConversation } from '@/features/chat';
import { cn } from '@/lib/utils';
import { describeLineRange, quotedLines, shortRevision } from '@/utils/codeRange';

import { refreshCodeTangent } from '../api/queries';
import { describeAnchor, type CodeTangent } from '../model/anchor';

const STARTERS_NOTE = 'Ask a follow-up about these lines.';

/**
 * A tangent on code, small enough to sit under the lines it is about: the
 * lines as they were quoted, the conversation with its answers as they stream,
 * and a box for the next question. "Open in panel" moves it to the tangents
 * panel of the chat it hangs from, which has more room.
 */
export function CodeTangentCard({ tangent, onClose, autoFocus = false, embedded = false, className }: {
  tangent: CodeTangent;
  /** Puts the card away. The tangent stays, and so does its mark in the gutter. */
  onClose: () => void;
  autoFocus?: boolean;
  /** Flush inside a pre-indented review block instead of adding Explorer's gutter margins. */
  embedded?: boolean;
  className?: string;
}) {
  const queryClient = useQueryClient();
  const [collapsed, setCollapsed] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const renameConversation = useRenameConversation();
  const { anchor } = tangent;
  const refresh = useCallback(() => refreshCodeTangent(queryClient, tangent), [queryClient, tangent]);
  const openInPanel = () => conversationUiStore.setState({ requestedTangent: { parentId: tangent.parentId, tangentId: tangent.id } });

  return (
    <section
      aria-label={`Tangent on ${describeAnchor(anchor)}`}
      onKeyDown={(event) => {
        if (event.key === 'Escape' && !event.defaultPrevented) {
          event.stopPropagation();
          onClose();
        }
      }}
      className={cn(
        'box-border overflow-hidden rounded-lg border border-border-default border-l-2 border-l-accent bg-surface',
        embedded ? 'w-full min-w-0 max-w-full' : 'my-2 ml-10 mr-4',
        className,
      )}
    >
      <header className="flex h-9 items-center gap-1 border-b border-border-subtle px-2.5">
        <GitBranch className="h-3.5 w-3.5 shrink-0 text-accent" aria-hidden="true" />
        {renaming ? (
          <InlineTitleEditor
            key={tangent.id}
            value={tangent.title}
            ariaLabel={`Rename tangent: ${tangent.title}`}
            emptyMessage="Tangent title cannot be empty."
            saveLabel="Save tangent title"
            onSave={(nextTitle) => renameConversation(tangent.id, nextTitle)}
            onCancel={() => setRenaming(false)}
          />
        ) : (
          <h3
            onDoubleClick={() => setRenaming(true)}
            className="min-w-0 flex-1 truncate text-[12.5px] font-medium text-text-primary"
            title={tangent.title}
          >
            {tangent.title}
            {anchor.revision && <span className="font-normal text-text-muted"> · commit {shortRevision(anchor.revision)}</span>}
          </h3>
        )}
        {!renaming && tangent.replies > 0 && (
          <span className="shrink-0 text-[11px] tabular-nums text-text-muted">{tangent.replies === 1 ? '1 answer' : `${tangent.replies} answers`}</span>
        )}
        {!renaming && (
          <IconButton label="Rename tangent" onClick={() => setRenaming(true)}>
            <Pencil />
          </IconButton>
        )}
        <IconButton label="Open in panel" onClick={openInPanel}><PanelRightOpen /></IconButton>
        <IconButton label={collapsed ? 'Show the conversation' : 'Hide the conversation'} onClick={() => setCollapsed((value) => !value)}>
          {collapsed ? <ChevronDown /> : <ChevronUp />}
        </IconButton>
        <span aria-hidden="true" className="mx-0.5 h-4 w-px shrink-0 bg-border-subtle" />
        <IconButton label="Close tangent" onClick={onClose}><X /></IconButton>
      </header>
      <CodeExcerpt
        path={anchor.path}
        text={quotedLines(anchor.excerpt)}
        startLine={anchor.startLine}
        className="max-h-36 overflow-y-auto rounded-none border-0 border-b border-border-subtle"
      />
      {collapsed ? (
        <p className="px-3 py-2 text-xs text-text-muted">{describeLineRange(anchor.startLine, anchor.lineCount)} · conversation hidden</p>
      ) : (
        <div className="flex max-h-[22rem] min-h-[12rem] flex-col">
          <TangentConversation conversationId={tangent.id} inheritedCount={tangent.inherited} onTurnEnd={refresh}>
            <ChatPanel embedded showErrorBanner autoFocus={autoFocus} startersNote={STARTERS_NOTE} />
          </TangentConversation>
        </div>
      )}
    </section>
  );
}
