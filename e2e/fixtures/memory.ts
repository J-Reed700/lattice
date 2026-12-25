import type { Page } from '@playwright/test';
import type {
  HubProposalDecisionDto,
  HubProposalDto,
  MemoryCatalogItemDto,
  MemoryCatalogRequestDto,
  MemoryCommandRequestDto,
  MemoryCreateRequestDto,
  MemoryRevisionDto,
} from '../../src/lib/bindings';
import { installShell, STAMP, type ShellBackend } from './shell';
import { serveCommands, type MockArgs } from './tauri';

export const WORK_SPACE = { spaceId: 'space_work', spaceName: 'Work' };

export interface MemoryBackend extends ShellBackend {
  state: { memories: MemoryCatalogItemDto[]; proposals: HubProposalDto[] };
}

export function memoryItem(overrides: Partial<MemoryCatalogItemDto> & { id: string; label: string }): MemoryCatalogItemDto {
  return {
    conversationId: 'manual_memory:personal',
    conversationTitle: 'Saved memories',
    isSystemLedger: true,
    kind: 'user_fact',
    state: 'active',
    scope: 'personal',
    spaceId: null,
    spaceName: null,
    spaceSensitivity: 'personal',
    origin: 'manual',
    learnedAt: STAMP,
    validFrom: null,
    validUntil: null,
    verifiedAt: null,
    forgotten: false,
    supersededBy: null,
    evidence: [],
    ...overrides,
  };
}

export function proposal(overrides: Partial<HubProposalDto> & { id: string }): HubProposalDto {
  return {
    clientId: 'client_code',
    clientName: 'Claude Code',
    operationId: `op_${overrides.id}`,
    proposalKind: 'remember',
    reviseAction: null,
    targetMemoryId: null,
    targetMemoryStatement: null,
    statement: null,
    reason: null,
    kind: 'user_fact',
    scope: 'personal',
    vaultId: null,
    vaultName: null,
    validFrom: null,
    validUntil: null,
    evidenceRefs: [],
    evidenceTrust: 'client',
    provenanceTrust: 'client',
    state: 'pending',
    originInstance: null,
    createdAt: STAMP,
    decidedAt: null,
    ...overrides,
  };
}

/** Not in use now, which includes a memory whose dates have not begun or are over. */
const isArchived = (item: MemoryCatalogItemDto) =>
  item.forgotten
  || item.state !== 'active'
  || (item.validFrom !== null && Date.parse(item.validFrom) > Date.now())
  || (item.validUntil !== null && Date.parse(item.validUntil) <= Date.now());

function matches(item: MemoryCatalogItemDto, request: MemoryCatalogRequestDto): boolean {
  if (request.lifecycle === 'archived' ? !isArchived(item) : isArchived(item)) return false;
  if (request.lifecycle === 'needs_verification' && item.verifiedAt) return false;
  if (request.lifecycle === 'expiring_soon' && !item.validUntil) return false;
  if (request.scope && request.scope !== 'all' && item.scope !== request.scope) return false;
  if (request.spaceId && item.spaceId !== request.spaceId) return false;
  if (request.kinds?.length && !request.kinds.includes(item.kind)) return false;
  if (request.origins?.length && !request.origins.includes(item.origin)) return false;
  return !request.text || item.label.toLowerCase().includes(request.text.toLowerCase());
}

/** The memory ledger and proposal queue, held in Node so they survive a reload. */
export async function installMemoryFixture(page: Page): Promise<MemoryBackend> {
  const shell = await installShell(page);
  const state: MemoryBackend['state'] = { memories: [], proposals: [] };
  let nextId = 0;
  const newId = () => `mem_${(nextId += 1)}`;
  const find = (id: string) => {
    const item = state.memories.find((memory) => memory.id === id);
    if (!item) throw new Error(`No memory ${id}`);
    return item;
  };

  const apply = (request: Pick<MemoryCommandRequestDto, 'action' | 'text' | 'scope' | 'spaceId'>, item: MemoryCatalogItemDto): string => {
    switch (request.action) {
      case 'verify':
        item.verifiedAt = STAMP;
        return item.id;
      case 'forget':
        item.forgotten = true;
        return item.id;
      case 'restore':
        item.forgotten = false;
        return item.id;
      case 'scope':
        item.scope = request.scope ?? item.scope;
        item.spaceId = request.scope === 'space' ? request.spaceId : null;
        item.spaceName = request.scope === 'space' ? WORK_SPACE.spaceName : null;
        return item.id;
      case 'correct': {
        const corrected = memoryItem({ ...item, id: newId(), label: request.text ?? item.label, verifiedAt: STAMP });
        item.state = 'superseded';
        item.supersededBy = corrected.id;
        state.memories.unshift(corrected);
        return corrected.id;
      }
      default:
        throw new Error(`Unknown memory action ${request.action}`);
    }
  };

  const revisionsOf = (item: MemoryCatalogItemDto): MemoryRevisionDto[] => {
    const lineage = [item];
    for (let previous = state.memories.find((memory) => memory.supersededBy === item.id); previous;) {
      lineage.push(previous);
      const { id } = previous;
      previous = state.memories.find((memory) => memory.supersededBy === id);
    }
    return lineage.map(({ id, label, state: revisionState, learnedAt, supersededBy }) => ({
      id, label, state: revisionState, learnedAt, supersededBy,
    }));
  };

  const decide = (args: MockArgs, decision: 'accepted' | 'rejected'): HubProposalDecisionDto => {
    const index = state.proposals.findIndex((candidate) => candidate.id === args.proposalId);
    const decided = state.proposals[index];
    if (!decided) throw new Error(`No proposal ${String(args.proposalId)}`);
    state.proposals.splice(index, 1);
    let memoryId: string | null = null;
    if (decision === 'accepted') {
      if (decided.targetMemoryId) {
        memoryId = apply({ action: decided.reviseAction ?? '', text: decided.statement, scope: null, spaceId: null }, find(decided.targetMemoryId));
      } else {
        memoryId = newId();
        state.memories.unshift(memoryItem({ id: memoryId, label: decided.statement ?? '', origin: 'hub_proposed' }));
      }
    }
    return { proposalId: decided.id, state: decision, alreadyDecided: false, memoryId };
  };

  await serveCommands(page, () => ({
    memory_list_catalog: (args) => ({
      items: state.memories.filter((item) => matches(item, args.request as MemoryCatalogRequestDto)),
      nextCursor: null,
    }),
    memory_get_summary_counts: () => {
      const active = state.memories.filter((item) => !isArchived(item));
      return {
        active: active.length,
        personal: active.filter((item) => item.scope === 'personal').length,
        needsVerification: active.filter((item) => !item.verifiedAt).length,
        expiringSoon: active.filter((item) => item.validUntil).length,
        archived: state.memories.length - active.length,
        bySpace: [{
          ...WORK_SPACE,
          sensitivity: 'personal',
          activeCount: active.filter((item) => item.spaceId === WORK_SPACE.spaceId).length,
        }],
      };
    },
    memory_get_detail: (args) => {
      const item = find(String(args.memoryId));
      return { item, revisions: revisionsOf(item) };
    },
    memory_create: (args) => {
      const request = args.request as MemoryCreateRequestDto;
      const id = newId();
      const inSpace = request.scope === 'space';
      state.memories.unshift(memoryItem({
        id,
        label: request.text,
        kind: request.kind,
        scope: request.scope,
        spaceId: inSpace ? request.spaceId : null,
        spaceName: inSpace ? WORK_SPACE.spaceName : null,
        validFrom: request.validFrom,
        validUntil: request.validUntil,
      }));
      return { itemId: id };
    },
    memory_apply_command: (args) => {
      const request = args.request as MemoryCommandRequestDto;
      return { itemId: apply(request, find(request.memoryId)) };
    },
    memory_bulk_command: (args) => {
      const request = args.request as { action: string; memoryIds: string[]; scope: string | null; spaceId: string | null };
      request.memoryIds.forEach((id) => apply({ ...request, text: null }, find(id)));
      return { updatedCount: request.memoryIds.length, skippedIds: [], failure: null };
    },
    hub_preview_memory_access: () => [
      { clientId: 'client_code', clientName: 'Claude Code', canRead: true, canSync: false, blockReason: null },
      { clientId: 'client_drop', clientName: 'Drop box', canRead: false, canSync: false, blockReason: 'no_read_access' },
    ],
    hub_pending_proposal_count: () => state.proposals.length,
    hub_list_proposals: () => ({ items: state.proposals, nextCursor: null, totalPending: state.proposals.length }),
    hub_accept_proposal: (args) => decide(args, 'accepted'),
    hub_reject_proposal: (args) => decide(args, 'rejected'),
  }));

  return { ...shell, state };
}
