import type { ConversationSpaceDto } from '@/types';

interface ImportScopeSelectProps {
  value: string;
  onChange: (_spaceId: string) => void;
  spaces: ConversationSpaceDto[];
  /** Offer "Unscoped" — only when no conversation is open to scope the import to. */
  allowUnscoped: boolean;
  className?: string;
}

/** The space a web source imported from the reader lands in. */
export const ImportScopeSelect = ({
  value,
  onChange,
  spaces,
  allowUnscoped,
  className = '',
}: ImportScopeSelectProps) => (
  <label
    className={`inline-flex items-center gap-1.5 text-xs text-text-secondary ${className}`.trim()}
  >
    <span className="text-text-muted">Scope</span>
    <select
      value={value}
      onChange={(event) => onChange(event.target.value)}
      className="h-7 max-w-44 rounded-md border-0 bg-transparent pl-1.5 pr-6 text-xs font-medium text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
    >
      {allowUnscoped && <option value="">Unscoped</option>}
      {spaces.map((space) => (
        <option key={space.id} value={space.id}>
          {space.name}
          {space.isArchived ? ' (archived)' : ''}
        </option>
      ))}
    </select>
  </label>
);
