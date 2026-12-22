import type { MemoryCatalogItemDto } from '@/lib/bindings';

/**
 * Pure presentation helpers for Memory Workspace & Memory Hub Control Plane.
 * Zero I/O, zero policy re-implementation (all access verdicts come from Rust).
 */

export const WRITABLE_MEMORY_KINDS = [
  { value: 'user_fact', label: 'Fact' },
  { value: 'preference', label: 'Preference' },
  { value: 'constraint', label: 'Requirement' },
  { value: 'goal', label: 'Goal' },
  { value: 'decision', label: 'Decision' },
  { value: 'open_question', label: 'Open question' },
] as const;

export const ALL_MEMORY_KINDS = [
  ...WRITABLE_MEMORY_KINDS,
  { value: 'established_fact', label: 'Established fact' },
  { value: 'unresolved_change', label: 'Unresolved change' },
] as const;

export const MEMORY_ORIGIN_LABELS: Record<string, string> = {
  manual: 'Manual',
  chat_extracted: 'Chat',
  hub_proposed: 'Agent proposal',
  hub_pulled: 'Synced from Hub',
};

export const SENSITIVITY_LEVELS = ['public', 'personal', 'sensitive', 'restricted'] as const;

export type SensitivityLevel = (typeof SENSITIVITY_LEVELS)[number];

export const SENSITIVITY_META: Record<
  SensitivityLevel,
  { label: string; shortLabel: string; description: string; toneClass: string }
> = {
  public: {
    label: 'Public',
    shortLabel: 'Public',
    description: 'Shareable with any read-capable client.',
    toneClass: 'bg-[hsl(var(--text-primary)/0.06)] text-text-secondary',
  },
  personal: {
    label: 'Personal',
    shortLabel: 'Personal',
    description: 'Default vault level. Readable by Personal and Sensitive clients.',
    toneClass: 'bg-[hsl(var(--accent)/0.12)] text-[hsl(var(--accent))]',
  },
  sensitive: {
    label: 'Sensitive',
    shortLabel: 'Sensitive',
    description: 'Restricted to owner-tier clients with a Sensitive ceiling.',
    toneClass: 'bg-[hsl(var(--warning)/0.16)] text-[hsl(var(--warning-fg))]',
  },
  restricted: {
    label: 'Restricted',
    shortLabel: 'Restricted',
    description: 'Never leaves Lattice. Cannot be granted to any external client.',
    toneClass: 'bg-[hsl(var(--danger)/0.14)] text-[hsl(var(--danger-fg))]',
  },
};

export function normalizeSensitivity(raw: string | null | undefined): SensitivityLevel {
  switch (raw) {
    case 'public':
    case 'personal':
    case 'sensitive':
    case 'restricted':
      return raw;
    default:
      return 'personal';
  }
}

export function formatMemoryKind(kind: string): string {
  const found = ALL_MEMORY_KINDS.find((k) => k.value === kind);
  return found ? found.label : kind.replace(/_/g, ' ');
}

export function formatMemoryOrigin(origin: string): string {
  return MEMORY_ORIGIN_LABELS[origin] ?? origin.replace(/_/g, ' ');
}

/** Who can read a memory, in the words used on its row. */
export function formatMemoryAudience(
  item: Pick<MemoryCatalogItemDto, 'scope' | 'spaceName'>,
): string {
  switch (item.scope) {
    case 'personal':
      return 'Personal';
    case 'space':
      return item.spaceName ?? 'Space';
    case 'folder':
      return 'Folder chats';
    case 'course':
      return 'Course chats';
    default:
      return 'Private';
  }
}

/**
 * Turns a picked day into the timestamp the ledger stores. A day that was not
 * changed keeps its original time, which a synced memory may have.
 */
export function dayToTimestamp(day: string, original?: string | null): string | null {
  if (!day) return null;
  return original?.slice(0, 10) === day ? original : `${day}T00:00:00Z`;
}

export function formatBlockReason(reason: string | null | undefined): string {
  switch (reason) {
    case 'restricted':
      return 'Vault is Restricted';
    case 'above_ceiling':
      return 'Above read ceiling';
    case 'not_in_allowlist':
      return 'Not in vault allowlist';
    case 'no_read_access':
      return 'Write-only client';
    case 'no_write_access':
      return 'Read-only client';
    case 'missing_capability':
      return 'Missing capability';
    case 'personal_memory_disabled':
      return 'Personal memory disabled';
    case 'private_scope':
      return 'Private scope (never shared)';
    default:
      return 'Blocked by policy';
  }
}

export function formatShortDate(iso: string | null | undefined): string {
  if (!iso) return '';
  return iso.slice(0, 10);
}

export function formatByteSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}
