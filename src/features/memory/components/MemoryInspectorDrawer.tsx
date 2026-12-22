import {
  ArrowUpRight,
  Check,
  CheckCircle2,
  Edit3,
  History,
  RotateCcw,
  ShieldCheck,
  Trash2,
  X,
} from 'lucide-react';

import {
  Button,
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from '@/components/ui';
import { useHubMemoryAccessQuery } from '@/features/hub/api/queries';
import {
  useIsMemoryCommandRunning,
  useMemoryDetailQuery,
  useMemoryMutations,
} from '@/features/memory/api/queries';
import { useCoveringPanel } from '@/features/memory/hooks/useCoveringPanel';
import {
  formatBlockReason,
  formatClientAccess,
  formatMemoryKind,
  formatMemoryOrigin,
  formatRevisionStatus,
  formatShortDate,
  isPrivateScope,
} from '@/features/memory/model/formatters';
import { MemoryStatusBadges } from '@/features/memory/shared/MemoryStatusBadges';
import { SensitivityBadge } from '@/features/memory/shared/SensitivityBadge';
import type { MemoryCatalogItemDto, MemorySpaceCountDto } from '@/lib/bindings';
import { toast } from '@/stores/toastStore';

interface MemoryInspectorDrawerProps {
  memoryId: string | null;
  spaces: MemorySpaceCountDto[];
  /** False until the spaces list has arrived, so no space is called archived early. */
  spacesLoaded: boolean;
  onClose: () => void;
  onEdit: (item: MemoryCatalogItemDto) => void;
  onOpenConversation: (conversationId: string) => void;
}

export function MemoryInspectorDrawer({
  memoryId,
  spaces,
  spacesLoaded,
  onClose,
  onEdit,
  onOpenConversation,
}: MemoryInspectorDrawerProps) {
  const detailQuery = useMemoryDetailQuery(memoryId);
  const accessQuery = useHubMemoryAccessQuery(memoryId);
  const { applyCommand } = useMemoryMutations();
  const isBusy = useIsMemoryCommandRunning();
  const { panelRef, close } = useCoveringPanel(memoryId, onClose);

  if (!memoryId) return null;

  const item = detailQuery.data?.item;
  const revisions = detailQuery.data?.revisions ?? [];
  const isActive = item ? item.state === 'active' && !item.forgotten : false;

  const runAction = async (
    action: string,
    extras?: { scope?: string | null; spaceId?: string | null },
    successText?: string,
  ) => {
    if (!item) return;
    try {
      await applyCommand.mutateAsync({
        action,
        memoryId: item.id,
        text: null,
        scope: extras?.scope ?? null,
        spaceId: extras?.spaceId ?? null,
        validFrom: null,
        validUntil: null,
      });
      if (successText) toast.success(successText);
    } catch (error) {
      toast.error('Could not update memory', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  return (
    <aside
      ref={panelRef}
      tabIndex={-1}
      aria-label="Memory details"
      // Beside the list there is no room for both below `lg`, so it covers it.
      className="flex w-[340px] shrink-0 flex-col border-l border-border-subtle bg-surface/60 focus:outline-hidden focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring max-lg:absolute max-lg:inset-y-0 max-lg:right-0 max-lg:z-20 max-lg:max-w-full max-lg:bg-surface max-lg:shadow-lg"
    >
      <div className="flex items-center justify-between border-b border-border-subtle px-4 py-3">
        <span className="text-xs font-semibold uppercase tracking-wider text-text-tertiary">
          Memory details
        </span>
        <button
          type="button"
          onClick={close}
          aria-label="Close details"
          className="rounded-md p-1 text-text-muted hover:bg-[hsl(var(--text-primary)/0.06)] hover:text-text-primary"
        >
          <X className="h-4 w-4" />
        </button>
      </div>

      <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-4 py-4">
        {detailQuery.isPending && (
          <p className="text-xs text-text-muted">Loading memory details…</p>
        )}

        {detailQuery.error && (
          <p role="alert" className="text-xs text-danger-fg">
            {detailQuery.error.message}
          </p>
        )}

        {item && (
          <>
            {/* Statement & badges */}
            <div>
              <div className="flex flex-wrap items-center gap-1.5">
                <span className="rounded bg-[hsl(var(--text-primary)/0.06)] px-1.5 py-0.5 text-xxs font-medium text-text-secondary">
                  {formatMemoryKind(item.kind)}
                </span>
                <span className="rounded bg-[hsl(var(--text-primary)/0.05)] px-1.5 py-0.5 text-xxs text-text-tertiary">
                  {formatMemoryOrigin(item.origin)}
                </span>
                {!isPrivateScope(item.scope) && (
                  <SensitivityBadge sensitivity={item.spaceSensitivity} />
                )}
                <MemoryStatusBadges item={item} />
              </div>

              <p className="mt-2.5 text-sm font-medium leading-relaxed text-text-primary">
                {item.label}
              </p>

              <p className="mt-2 text-xs text-text-muted tabular-nums">
                Saved {formatShortDate(item.learnedAt)}
                {item.verifiedAt
                  ? ` · Checked ${formatShortDate(item.verifiedAt)}`
                  : ' · Unchecked'}
                {item.validFrom ? ` · From ${formatShortDate(item.validFrom)}` : ''}
                {item.validUntil ? ` · Until ${formatShortDate(item.validUntil)}` : ''}
              </p>
            </div>

            {/* Actions */}
            <div className="flex flex-wrap gap-2 border-y border-border-subtle py-3">
              {isActive && (
                <>
                  {!item.verifiedAt && (
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={isBusy}
                      onClick={() => void runAction('verify', undefined, 'Marked as checked')}
                    >
                      <CheckCircle2 className="mr-1.5 h-3.5 w-3.5" />
                      Verify
                    </Button>
                  )}
                  <Button
                    size="sm"
                    variant="outline"
                    disabled={isBusy}
                    onClick={() => onEdit(item)}
                  >
                    <Edit3 className="mr-1.5 h-3.5 w-3.5" />
                    Correct
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    className="text-text-tertiary hover:text-danger-fg"
                    disabled={isBusy}
                    onClick={() => void runAction('forget', undefined, 'Memory forgotten')}
                  >
                    <Trash2 className="mr-1.5 h-3.5 w-3.5" />
                    Forget
                  </Button>
                </>
              )}

              {item.forgotten && !item.supersededBy && (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={isBusy}
                  onClick={() => void runAction('restore', undefined, 'Memory restored')}
                >
                  <RotateCcw className="mr-1.5 h-3.5 w-3.5" />
                  Restore memory
                </Button>
              )}

              {!item.isSystemLedger && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => onOpenConversation(item.conversationId)}
                >
                  Open chat
                  <ArrowUpRight className="ml-1 h-3.5 w-3.5" />
                </Button>
              )}
            </div>

            {/* Scope changer */}
            {isActive && (
              <div>
                <span className="mb-1.5 block text-xxs font-medium uppercase tracking-wider text-text-tertiary">
                  Sharing scope
                </span>
                <Select
                  value={item.scope === 'space' ? `space:${item.spaceId ?? ''}` : item.scope}
                  disabled={isBusy}
                  onValueChange={(value) => {
                    if (value === 'personal') {
                      void runAction('scope', { scope: 'personal' }, 'Moved to Personal scope');
                    } else if (value === 'conversation') {
                      void runAction(
                        'scope',
                        { scope: 'conversation' },
                        'Restricted to source conversation',
                      );
                    } else if (value.startsWith('space:')) {
                      const nextSpaceId = value.slice('space:'.length);
                      void runAction(
                        'scope',
                        { scope: 'space', spaceId: nextSpaceId },
                        'Updated space scope',
                      );
                    }
                  }}
                >
                  <SelectTrigger aria-label="Change memory scope">
                    <SelectValue />
                  </SelectTrigger>
                  <SelectContent>
                    <SelectItem value="personal">Personal (all conversations)</SelectItem>
                    {item.isSystemLedger ? (
                      item.scope === 'conversation' && (
                        <SelectItem value="conversation" disabled>
                          Private (not used in any chat)
                        </SelectItem>
                      )
                    ) : (
                      <SelectItem value="conversation">Source conversation only</SelectItem>
                    )}
                    {(item.scope === 'folder' || item.scope === 'course') && (
                      <SelectItem value={item.scope} disabled>
                        {item.scope === 'folder' ? 'Chats in its folder' : 'Chats in its course'}
                      </SelectItem>
                    )}
                    {item.scope === 'space' && !spaces.some((sp) => sp.spaceId === item.spaceId) && (
                      <SelectItem value={`space:${item.spaceId ?? ''}`} disabled>
                        Space: {item.spaceName ?? 'Unknown'}
                        {spacesLoaded && ' (archived)'}
                      </SelectItem>
                    )}
                    {spaces.map((sp) => (
                      <SelectItem key={sp.spaceId} value={`space:${sp.spaceId}`}>
                        Space: {sp.spaceName}
                      </SelectItem>
                    ))}
                  </SelectContent>
                </Select>
              </div>
            )}

            {/* Evidence */}
            <div>
              <h4 className="text-xxs font-medium uppercase tracking-wider text-text-tertiary">
                Quoted evidence
              </h4>
              {item.evidence.length === 0 ? (
                <p className="mt-1.5 text-xs italic text-text-muted">No quotation recorded.</p>
              ) : (
                <ul className="mt-2 space-y-2">
                  {item.evidence.map((ev, idx) => (
                    <li
                      key={`${ev.messageId}-${ev.startByte}-${idx}`}
                      className="rounded-lg border border-border-subtle bg-surface-sunken/50 p-2.5"
                    >
                      {ev.text ? (
                        <blockquote className="border-l-2 border-accent/50 pl-2.5 font-serif text-sm italic leading-relaxed text-text-secondary">
                          “{ev.text}”
                        </blockquote>
                      ) : (
                        <p className="text-xs italic text-text-muted">
                          Source message was edited or removed.
                        </p>
                      )}
                      <p className="mt-1 text-xxs text-text-tertiary">
                        {ev.role} · message {ev.sequence}
                      </p>
                    </li>
                  ))}
                </ul>
              )}
            </div>

            {/* External Access (computed by pure Rust Policy) */}
            <div>
              <div className="flex items-center gap-1.5">
                <ShieldCheck className="h-3.5 w-3.5 text-text-muted" />
                <h4 className="text-xxs font-medium uppercase tracking-wider text-text-tertiary">
                  Connected apps
                </h4>
              </div>
              {accessQuery.isPending ? (
                <p className="mt-1.5 text-xs text-text-muted">Checking access…</p>
              ) : accessQuery.error ? (
                <p role="alert" className="mt-1.5 text-xs text-danger-fg">
                  Could not check who can read this: {accessQuery.error.message}
                </p>
              ) : (accessQuery.data?.length ?? 0) === 0 ? (
                <p className="mt-1.5 text-xs text-text-muted">
                  No active external clients registered.
                </p>
              ) : (
                <ul className="mt-2 space-y-1.5">
                  {accessQuery.data?.map((client) => {
                    const access = formatClientAccess(client);
                    return (
                      <li
                        key={client.clientId}
                        className="flex items-center justify-between gap-2 rounded-lg border border-border-subtle bg-surface px-2.5 py-1.5 text-xs"
                      >
                        <span className="min-w-0 truncate font-medium text-text-primary">
                          {client.clientName}
                        </span>
                        {access ? (
                          <span className="inline-flex shrink-0 items-center gap-1 text-xxs font-medium text-[hsl(var(--success-fg))]">
                            <Check className="h-3 w-3" />
                            {access}
                          </span>
                        ) : (
                          <span className="shrink-0 text-xxs text-text-muted">
                            {formatBlockReason(client.blockReason)}
                          </span>
                        )}
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>

            {/* Revision Lineage */}
            {revisions.length > 1 && (
              <div>
                <div className="flex items-center gap-1.5">
                  <History className="h-3.5 w-3.5 text-text-muted" />
                  <h4 className="text-xxs font-medium uppercase tracking-wider text-text-tertiary">
                    Revision history ({revisions.length})
                  </h4>
                </div>
                <ol className="mt-2 space-y-2 border-l border-border-subtle pl-3">
                  {revisions.map((rev) => (
                    <li key={rev.id} className="text-xs">
                      <p className="text-xxs text-text-muted tabular-nums">
                        {formatShortDate(rev.learnedAt)} · {formatRevisionStatus(rev, item)}
                      </p>
                      <p className="mt-0.5 text-text-secondary">{rev.label}</p>
                    </li>
                  ))}
                </ol>
              </div>
            )}
          </>
        )}
      </div>
    </aside>
  );
}
