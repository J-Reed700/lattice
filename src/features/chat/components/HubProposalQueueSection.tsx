import { useMemo } from 'react';

import { Check, ChevronRight, ShieldAlert, X } from 'lucide-react';

import { Button } from '@/components/ui';
import {
  useHubProposalDecisions,
  useHubProposalsQuery,
  type HubProposalAction,
} from '@/features/chat/hooks/useHubProposals';
import type { HubProposalDto } from '@/lib/bindings';
import { localDayOf } from '@/utils/validityDates';

interface HubProposalQueueSectionProps {
  isOpen: boolean;
}

type ActionBadge = {
  label: string;
  className: string;
};

type TrustPresentation =
  | {
      kind: 'untrusted_evidence';
      badgeLabel: string;
      note: string;
    }
  | {
      kind: 'owner_no_evidence' | 'no_evidence';
      badgeLabel: string;
      note: string;
    }
  | {
      kind: 'evidence';
      badgeLabel: string;
    };

function readableLabel(value: string): string {
  return value.replace(/_/g, ' ');
}

function describeAction(proposal: HubProposalDto): ActionBadge {
  if (proposal.proposalKind === 'remember') {
    return {
      label: 'Remember',
      className: 'bg-[hsl(var(--accent)/0.14)] text-[hsl(var(--accent))]',
    };
  }
  switch (proposal.reviseAction) {
    case 'correct':
      return {
        label: 'Correct',
        className: 'bg-[hsl(var(--accent)/0.14)] text-[hsl(var(--accent))]',
      };
    case 'forget':
      return {
        label: 'Forget',
        className: 'bg-[hsl(var(--danger)/0.14)] text-[hsl(var(--danger-fg))]',
      };
    case 'verify':
      return {
        label: 'Verify',
        className: 'bg-[hsl(var(--text-primary)/0.07)] text-text-secondary',
      };
    default:
      return {
        label: proposal.reviseAction ? readableLabel(proposal.reviseAction) : 'Revise',
        className: 'bg-[hsl(var(--text-primary)/0.07)] text-text-secondary',
      };
  }
}

function describeScope(proposal: HubProposalDto): string | null {
  if (proposal.scope === 'personal') return 'Personal';
  if (proposal.scope === 'space') return proposal.vaultName ?? proposal.vaultId ?? 'Space';
  return null;
}

function describeSummary(proposal: HubProposalDto): string {
  if (proposal.proposalKind === 'revise' && proposal.reviseAction !== 'correct') {
    if (proposal.targetMemoryStatement?.trim()) {
      return proposal.targetMemoryStatement;
    }
    switch (proposal.reviseAction) {
      case 'forget':
        return 'Forget saved memory';
      case 'verify':
        return 'Verify saved memory';
      default:
        return 'Revise saved memory';
    }
  }
  if (proposal.statement?.trim()) {
    return proposal.statement;
  }
  if (proposal.proposalKind === 'revise' && proposal.reviseAction === 'correct') {
    return 'Correct saved memory';
  }
  return 'Proposed memory';
}

function classifyTrust(proposal: HubProposalDto): TrustPresentation {
  if (proposal.evidenceRefs.length > 0 && proposal.evidenceTrust === 'untrusted') {
    return {
      kind: 'untrusted_evidence',
      badgeLabel: 'Untrusted source',
      note: 'Check this carefully before accepting — one or more cited sources could not be confirmed as trusted.',
    };
  }
  if (proposal.evidenceRefs.length === 0) {
    if (proposal.provenanceTrust === 'owner') {
      return {
        kind: 'owner_no_evidence',
        badgeLabel: 'From your device',
        note: 'From your device · review before accepting.',
      };
    }
    return {
      kind: 'no_evidence',
      badgeLabel: 'No evidence attached',
      note: 'No evidence attached · review before accepting.',
    };
  }
  if (proposal.evidenceTrust === 'owner') {
    return { kind: 'evidence', badgeLabel: 'Owner source' };
  }
  if (proposal.evidenceTrust === 'client') {
    return { kind: 'evidence', badgeLabel: 'Client source' };
  }
  return { kind: 'evidence', badgeLabel: readableLabel(proposal.evidenceTrust) };
}

function TrustBadge({ presentation }: { presentation: TrustPresentation }) {
  if (presentation.kind === 'untrusted_evidence') {
    return (
      <span
        className="inline-flex items-center gap-1 rounded border border-[hsl(var(--warning)/0.45)] bg-[hsl(var(--warning)/0.12)] px-1.5 py-0.5 text-xxs font-medium uppercase tracking-wide text-[hsl(var(--warning-fg))]"
        data-testid="hub-proposal-trust-untrusted"
      >
        <ShieldAlert className="h-3 w-3 shrink-0" strokeWidth={1.8} aria-hidden="true" />
        {presentation.badgeLabel}
      </span>
    );
  }
  if (presentation.kind === 'owner_no_evidence' || presentation.kind === 'no_evidence') {
    return (
      <span
        className="rounded bg-[hsl(var(--text-primary)/0.06)] px-1.5 py-0.5 text-xxs uppercase tracking-wide text-text-secondary"
        data-testid="hub-proposal-trust-review"
      >
        {presentation.badgeLabel}
      </span>
    );
  }
  return (
    <span className="rounded bg-[hsl(var(--text-primary)/0.05)] px-1.5 py-0.5 text-xxs uppercase tracking-wide text-text-tertiary">
      {presentation.badgeLabel}
    </span>
  );
}

interface ProposalCardProps {
  proposal: HubProposalDto;
  pendingAction: HubProposalAction | undefined;
  errorMessage: string | undefined;
  onAccept: (proposalId: string) => void;
  onReject: (proposalId: string) => void;
}

function HubProposalCard({
  proposal,
  pendingAction,
  errorMessage,
  onAccept,
  onReject,
}: ProposalCardProps) {
  const action = describeAction(proposal);
  const scopeLabel = describeScope(proposal);
  const summary = describeSummary(proposal);
  const trust = classifyTrust(proposal);
  const isUntrustedEvidence = trust.kind === 'untrusted_evidence';
  const isPending = pendingAction !== undefined;
  const targetStatement = proposal.targetMemoryStatement?.trim() || null;
  const showTargetStatementBelow =
    proposal.proposalKind === 'revise' &&
    proposal.reviseAction === 'correct' &&
    targetStatement !== null;
  const showTargetIdFallback =
    proposal.proposalKind === 'revise' &&
    targetStatement === null &&
    proposal.targetMemoryId !== null;
  const dateRange = [
    proposal.validFrom ? `From ${localDayOf(proposal.validFrom)}` : null,
    proposal.validUntil ? `Until ${localDayOf(proposal.validUntil)}` : null,
  ]
    .filter((part): part is string => part !== null)
    .join(' · ');

  return (
    <li
      className={`rounded-lg border p-3 ${
        isUntrustedEvidence
          ? 'border-[hsl(var(--warning)/0.45)] bg-[hsl(var(--warning)/0.06)]'
          : 'border-[hsl(var(--border-subtle))] bg-surface'
      }`}
      data-testid="hub-proposal-item"
      data-proposal-id={proposal.id}
    >
      <div className="flex flex-wrap items-center gap-1.5">
        <span
          className={`rounded px-1.5 py-0.5 text-xxs font-medium uppercase tracking-wide ${action.className}`}
        >
          {action.label}
        </span>
        {scopeLabel && (
          <span className="rounded bg-[hsl(var(--text-primary)/0.06)] px-1.5 py-0.5 text-xxs uppercase tracking-wide text-text-secondary">
            {scopeLabel}
          </span>
        )}
        {proposal.kind && (
          <span className="rounded bg-[hsl(var(--text-primary)/0.05)] px-1.5 py-0.5 text-xxs uppercase tracking-wide text-text-tertiary">
            {readableLabel(proposal.kind)}
          </span>
        )}
        <TrustBadge presentation={trust} />
      </div>

      <p
        className="mt-2 text-ui font-medium text-text-primary"
        data-testid="hub-proposal-summary"
      >
        {summary}
      </p>

      {showTargetStatementBelow && (
        <p
          className="mt-1.5 border-l-2 border-[hsl(var(--border-default))] pl-2.5 text-xs leading-relaxed text-text-secondary"
          data-testid="hub-proposal-target-statement"
        >
          Replaces: {targetStatement}
        </p>
      )}

      {showTargetIdFallback && (
        <p className="mt-1 text-xxs text-text-tertiary">
          Target memory: <code>{proposal.targetMemoryId}</code>
        </p>
      )}

      {proposal.reason && (
        <p className="mt-1 text-xs leading-relaxed text-text-secondary">
          Reason: {proposal.reason}
        </p>
      )}

      {dateRange && (
        <p className="mt-1 text-xxs tabular-nums text-text-muted">{dateRange}</p>
      )}

      {trust.kind === 'untrusted_evidence' && (
        <p
          className="mt-2 text-xs leading-relaxed text-[hsl(var(--warning-fg))]"
          data-testid="hub-proposal-untrusted-warning"
        >
          {trust.note}
        </p>
      )}

      {(trust.kind === 'owner_no_evidence' || trust.kind === 'no_evidence') && (
        <p
          className="mt-2 text-xs leading-relaxed text-text-muted"
          data-testid="hub-proposal-review-note"
        >
          {trust.note}
        </p>
      )}

      <p className="mt-2 text-xxs text-text-tertiary">
        From {proposal.clientName}
        {proposal.originInstance ? ` · via ${proposal.originInstance}` : ''}
      </p>

      {proposal.evidenceRefs.length > 0 && (
        <details className="group mt-2 rounded-md border border-[hsl(var(--border-subtle))] bg-[hsl(var(--text-primary)/0.02)] px-2.5 py-1.5">
          <summary className="flex cursor-pointer list-none items-center gap-1 text-xxs font-medium uppercase tracking-wide text-text-tertiary hover:text-text-secondary [&::-webkit-details-marker]:hidden">
            <ChevronRight
              className="h-3 w-3 shrink-0 transition-transform duration-fast group-open:rotate-90"
              strokeWidth={1.75}
              aria-hidden="true"
            />
            {proposal.evidenceRefs.length === 1
              ? '1 evidence source'
              : `${proposal.evidenceRefs.length} evidence sources`}
          </summary>
          <ul className="mt-1.5 list-none space-y-1 border-t border-[hsl(var(--border-subtle))] pt-1.5">
            {proposal.evidenceRefs.map((ref, index) => (
              <li key={`${ref}-${index}`} className="break-all text-xxs text-text-secondary">
                <code>{ref}</code>
              </li>
            ))}
          </ul>
        </details>
      )}

      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button
          type="button"
          size="sm"
          disabled={isPending}
          aria-label={`Accept proposal: ${summary}`}
          onClick={() => onAccept(proposal.id)}
        >
          <Check className="mr-1 h-3.5 w-3.5" strokeWidth={1.9} aria-hidden="true" />
          {pendingAction === 'accept' ? 'Accepting…' : 'Accept'}
        </Button>
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={isPending}
          aria-label={`Reject proposal: ${summary}`}
          onClick={() => onReject(proposal.id)}
        >
          <X className="mr-1 h-3.5 w-3.5" strokeWidth={1.9} aria-hidden="true" />
          {pendingAction === 'reject' ? 'Rejecting…' : 'Reject'}
        </Button>
      </div>

      {errorMessage && (
        <p
          className="mt-2 text-xs leading-relaxed text-[hsl(var(--danger-fg))]"
          role="alert"
          data-testid="hub-proposal-item-error"
        >
          {errorMessage}
        </p>
      )}
    </li>
  );
}

/**
 * Review queue for pending Memory Hub proposals (agent/spoke writes and revisions).
 * Renders nothing when idle with zero pending proposals so the memory panel stays uncluttered.
 */
export function HubProposalQueueSection({ isOpen }: HubProposalQueueSectionProps) {
  const proposalsQuery = useHubProposalsQuery(isOpen);
  const { pendingById, errorById, accept, reject } = useHubProposalDecisions();

  const proposals = useMemo(() => {
    const pages = proposalsQuery.data?.pages ?? [];
    const seen = new Set<string>();
    const items: HubProposalDto[] = [];
    for (const page of pages) {
      for (const item of page.items) {
        if (seen.has(item.id)) continue;
        seen.add(item.id);
        items.push(item);
      }
    }
    return items;
  }, [proposalsQuery.data]);

  if (!isOpen) return null;

  const listError = proposalsQuery.error?.message ?? null;
  const totalPending = proposalsQuery.data?.pages[0]?.totalPending ?? proposals.length;

  if (!listError && proposals.length === 0) return null;

  return (
    <section
      aria-labelledby="hub-proposals-heading"
      className="mb-5 border-b border-[hsl(var(--border-subtle))] pb-4"
      data-testid="hub-proposal-queue"
    >
      <div className="flex items-center gap-2">
        <h3
          id="hub-proposals-heading"
          className="text-xxs font-medium uppercase tracking-wide text-text-tertiary"
        >
          Pending proposals
        </h3>
        {totalPending > 0 && (
          <span
            className="rounded-full bg-[hsl(var(--accent)/0.14)] px-1.5 py-0.5 text-xxs font-medium tabular-nums text-[hsl(var(--accent))]"
            data-testid="hub-proposal-count"
          >
            {totalPending}
          </span>
        )}
      </div>
      <p className="mt-1 text-xs leading-relaxed text-text-muted">
        Proposed facts and edits from connected agents or devices wait here until you accept or reject them.
      </p>

      {listError && proposals.length === 0 && (
        <div
          className="mt-2 rounded-lg border border-[hsl(var(--danger)/0.4)] bg-[hsl(var(--danger)/0.08)] p-3"
          role="alert"
        >
          <p className="text-ui font-medium text-text-primary">Couldn&apos;t load proposals</p>
          <p className="mt-1 text-xs leading-relaxed text-text-secondary">{listError}</p>
          <button
            type="button"
            onClick={() => void proposalsQuery.refetch()}
            className="pressable mt-2 inline-flex h-7 items-center rounded-md bg-action px-2.5 text-xs font-medium text-action-fg"
          >
            Try again
          </button>
        </div>
      )}

      {proposals.length > 0 && (
        <ul className="mt-2.5 flex list-none flex-col gap-2">
          {proposals.map((proposal) => (
            <HubProposalCard
              key={proposal.id}
              proposal={proposal}
              pendingAction={pendingById[proposal.id]}
              errorMessage={errorById[proposal.id]}
              onAccept={accept}
              onReject={reject}
            />
          ))}
        </ul>
      )}

      {listError && proposals.length > 0 && (
        <p
          className="mt-2 text-xs leading-relaxed text-[hsl(var(--danger-fg))]"
          role="alert"
          data-testid="hub-proposal-load-more-error"
        >
          Couldn&apos;t load more proposals: {listError}
        </p>
      )}

      {proposalsQuery.hasNextPage && (
        <div className="mt-2.5 flex justify-center">
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={proposalsQuery.isFetchingNextPage}
            onClick={() => void proposalsQuery.fetchNextPage()}
          >
            {proposalsQuery.isFetchingNextPage ? 'Loading…' : 'Load more'}
          </Button>
        </div>
      )}
    </section>
  );
}
