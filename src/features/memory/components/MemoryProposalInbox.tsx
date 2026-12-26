import { Check, CheckCheck, Inbox, ShieldAlert, X } from 'lucide-react';

import { EmptyState } from '@/components/EmptyState';
import { Button } from '@/components/ui';
import { useHubProposalDecisions, useHubProposalsQuery } from '@/features/chat/hooks/useHubProposals';
import { useHubControlMutations } from '@/features/hub/api/queries';
import { formatMemoryKind, formatShortDate } from '@/shared/memory/formatters';
import {
  ProposalDates,
  ProposalEvidence,
  ProposalOrigin,
  ProposalTargetId,
} from '@/shared/memory/ProposalFacts';
import { toast } from '@/stores/toastStore';

const proposalCount = (count: number) => `${count} proposal${count === 1 ? '' : 's'}`;

export function MemoryProposalInbox() {
  const query = useHubProposalsQuery(true);
  const { pendingById, errorById, accept, reject } = useHubProposalDecisions();
  const { acceptOwnerProposals } = useHubControlMutations();

  const proposals = query.data?.pages.flatMap((page) => page.items) ?? [];
  const ownerSafeCount = proposals.filter(
    (p) => p.provenanceTrust === 'owner' && p.evidenceTrust === 'owner',
  ).length;

  const handleAcceptOwnerSafe = async () => {
    try {
      const res = await acceptOwnerProposals.mutateAsync();
      const accepted = `Accepted ${proposalCount(res.acceptedCount)} from your devices`;
      if (res.skippedCount > 0) {
        toast.warning(accepted, {
          message: `${proposalCount(res.skippedCount)} could not be accepted. Any still listed need a closer look.`,
        });
      } else {
        toast.success(accepted);
      }
    } catch (error) {
      toast.error('Could not accept proposals', {
        message: error instanceof Error ? error.message : String(error),
      });
    }
  };

  if (query.isPending) {
    return <p className="py-8 text-center text-xs text-text-muted">Loading pending proposals…</p>;
  }

  // A failed refresh or next page keeps what already loaded on screen.
  const retry = () =>
    void (query.isFetchNextPageError ? query.fetchNextPage() : query.refetch());
  const loadError = query.error && (
    <div
      role="alert"
      className="rounded-xl border border-danger/30 bg-danger/5 p-4 text-center"
    >
      <p className="text-xs text-danger-fg">Could not load proposals: {query.error.message}</p>
      <Button size="sm" variant="outline" className="mt-2" disabled={query.isFetching} onClick={retry}>
        Retry
      </Button>
    </div>
  );

  if (proposals.length === 0) {
    if (loadError) return loadError;
    return (
      <EmptyState
        icon={<Inbox strokeWidth={1.75} aria-hidden="true" />}
        title="No proposals awaiting review"
        description="Memories suggested by connected AI apps or sent from your other devices appear here."
      />
    );
  }

  return (
    <div className="space-y-3">
      {!query.isFetchNextPageError && loadError}

      {ownerSafeCount > 1 && (
        <div className="flex items-center justify-between rounded-xl border border-border-subtle bg-surface-sunken/50 px-3.5 py-2.5">
          <p className="text-xs text-text-secondary">
            {query.hasNextPage
              ? 'Some of these came from your own devices. Accepting them all includes any not loaded yet.'
              : `${ownerSafeCount} of these came from your own devices.`}
          </p>
          <Button
            size="sm"
            variant="outline"
            disabled={acceptOwnerProposals.isPending}
            onClick={() => void handleAcceptOwnerSafe()}
          >
            <CheckCheck className="mr-1.5 h-3.5 w-3.5" />
            Accept all from my devices
          </Button>
        </div>
      )}

      <ul className="space-y-3">
        {proposals.map((p) => {
          const pendingAction = pendingById[p.id];
          const err = errorById[p.id];
          const isUntrusted = p.evidenceTrust === 'untrusted';
          const isCorrectDiff =
            p.proposalKind === 'revise' &&
            p.reviseAction === 'correct' &&
            p.targetMemoryStatement &&
            p.statement;
          const scopeLabel =
            p.scope === 'personal'
              ? 'Personal'
              : p.scope === 'space'
                ? p.vaultName ?? p.vaultId ?? 'Space'
                : null;

          return (
            <li
              key={p.id}
              data-testid="memory-proposal-card"
              className="rounded-xl border border-border-subtle bg-surface p-4"
            >
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-1.5">
                  <span className="rounded bg-accent/15 px-1.5 py-0.5 text-xxs font-medium uppercase tracking-wide text-accent">
                    {p.proposalKind === 'remember'
                      ? 'Remember'
                      : p.reviseAction ?? 'Revise'}
                  </span>
                  {p.kind && (
                    <span className="rounded bg-[hsl(var(--text-primary)/0.06)] px-1.5 py-0.5 text-xxs text-text-secondary">
                      {formatMemoryKind(p.kind)}
                    </span>
                  )}
                  {scopeLabel && (
                    <span className="rounded bg-[hsl(var(--text-primary)/0.05)] px-1.5 py-0.5 text-xxs text-text-tertiary">
                      {scopeLabel}
                    </span>
                  )}
                  {isUntrusted && (
                    <span className="inline-flex items-center gap-1 rounded border border-[hsl(var(--warning)/0.45)] bg-[hsl(var(--warning)/0.12)] px-1.5 py-0.5 text-xxs font-medium text-[hsl(var(--warning-fg))]">
                      <ShieldAlert className="h-3 w-3" />
                      Untrusted source
                    </span>
                  )}
                </div>
                <span className="text-xxs text-text-muted tabular-nums">
                  {formatShortDate(p.createdAt)}
                </span>
              </div>

              {isCorrectDiff ? (
                <div className="mt-3 space-y-1.5 rounded-lg border border-border-subtle bg-surface-sunken/50 p-2.5 text-xs">
                  <p className="text-text-muted line-through">{p.targetMemoryStatement}</p>
                  <p className="font-medium text-text-primary">{p.statement}</p>
                </div>
              ) : (
                <p className="mt-2.5 text-sm font-medium text-text-primary">
                  {p.statement ?? p.targetMemoryStatement ?? 'Proposed revision'}
                </p>
              )}

              <ProposalTargetId proposal={p} />

              {p.reason && (
                <p className="mt-1.5 text-xs text-text-secondary">Reason: {p.reason}</p>
              )}

              <ProposalDates proposal={p} />

              {isUntrusted && (
                <p className="mt-2 text-xs text-[hsl(var(--warning-fg))]">
                  Review carefully — one or more cited sources could not be confirmed as trusted.
                </p>
              )}

              <ProposalOrigin proposal={p} />
              <ProposalEvidence proposal={p} />

              {err && (
                <p role="alert" className="mt-2 text-xs text-danger-fg">
                  {err}
                </p>
              )}

              <div className="mt-3 flex items-center gap-2">
                <Button
                  size="sm"
                  disabled={Boolean(pendingAction)}
                  onClick={() => accept(p.id)}
                >
                  <Check className="mr-1 h-3.5 w-3.5" />
                  {pendingAction === 'accept' ? 'Accepting…' : 'Accept'}
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={Boolean(pendingAction)}
                  onClick={() => reject(p.id)}
                >
                  <X className="mr-1 h-3.5 w-3.5" />
                  {pendingAction === 'reject' ? 'Rejecting…' : 'Reject'}
                </Button>
              </div>
            </li>
          );
        })}
      </ul>

      {query.isFetchNextPageError && loadError}

      {query.hasNextPage && !query.isFetchNextPageError && (
        <div className="pt-2 text-center">
          <Button
            size="sm"
            variant="outline"
            disabled={query.isFetchingNextPage}
            onClick={() => void query.fetchNextPage()}
          >
            {query.isFetchingNextPage ? 'Loading more…' : 'Load more proposals'}
          </Button>
        </div>
      )}
    </div>
  );
}
