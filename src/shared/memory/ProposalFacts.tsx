/**
 * The facts a pending proposal is decided on, shared by chat's queue and the
 * Memory page's inbox so the two cannot drift apart. Each renders nothing when
 * the proposal has nothing to say.
 */

import { ChevronRight } from 'lucide-react';

import type { HubProposalDto } from '@/lib/bindings';
import { localDayOf } from '@/utils/validityDates';

interface ProposalFactProps {
  proposal: HubProposalDto;
}

/** Names the memory a revision is about when its text is not there to show. */
export function ProposalTargetId({ proposal }: ProposalFactProps) {
  if (
    proposal.proposalKind !== 'revise' ||
    proposal.targetMemoryStatement?.trim() ||
    proposal.targetMemoryId === null
  ) {
    return null;
  }
  return (
    <p className="mt-1 text-xxs text-text-tertiary">
      Target memory: <code>{proposal.targetMemoryId}</code>
    </p>
  );
}

export function ProposalDates({ proposal }: ProposalFactProps) {
  const dateRange = [
    proposal.validFrom ? `From ${localDayOf(proposal.validFrom)}` : null,
    proposal.validUntil ? `Until ${localDayOf(proposal.validUntil)}` : null,
  ]
    .filter((part): part is string => part !== null)
    .join(' · ');
  return dateRange ? (
    <p className="mt-1 text-xxs tabular-nums text-text-muted">{dateRange}</p>
  ) : null;
}

export function ProposalOrigin({ proposal }: ProposalFactProps) {
  return (
    <p className="mt-2 text-xxs text-text-tertiary">
      From {proposal.clientName}
      {proposal.originInstance ? ` · via ${proposal.originInstance}` : ''}
    </p>
  );
}

export function ProposalEvidence({ proposal }: ProposalFactProps) {
  if (proposal.evidenceRefs.length === 0) return null;
  return (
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
  );
}
