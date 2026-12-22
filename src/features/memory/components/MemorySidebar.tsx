import {
  Archive,
  CheckCircle2,
  Clock,
  Inbox,
  Layers,
  Lock,
  Settings2,
  Shield,
  ShieldAlert,
  User,
} from 'lucide-react';

import { SidebarHeader } from '@/components/ui';
import { normalizeSensitivity } from '@/features/memory/model/formatters';
import type {
  HubHostStatusDto,
  HubSpokeStatusDto,
  MemorySummaryCountsDto,
} from '@/lib/bindings';
import { cn } from '@/lib/utils';

export type MemorySidebarView =
  | { kind: 'active' }
  | { kind: 'proposals' }
  | { kind: 'personal' }
  | { kind: 'needs_verification' }
  | { kind: 'expiring_soon' }
  | { kind: 'archived' }
  | { kind: 'space'; spaceId: string; spaceName: string };

interface MemorySidebarProps {
  view: MemorySidebarView;
  onSelectView: (next: MemorySidebarView) => void;
  counts: MemorySummaryCountsDto | undefined;
  pendingProposals: number;
  hostStatus: HubHostStatusDto | null | undefined;
  spokeStatus: HubSpokeStatusDto | null | undefined;
  /** Set when a Hub status request failed, so nothing is claimed about it. */
  hubStatusFailed: boolean;
  onOpenHubSettings: () => void;
}

export function MemorySidebar({
  view,
  onSelectView,
  counts,
  pendingProposals,
  hostStatus,
  spokeStatus,
  hubStatusFailed,
  onOpenHubSettings,
}: MemorySidebarProps) {
  const navItems: Array<{
    key: string;
    label: string;
    target: MemorySidebarView;
    icon: typeof Layers;
    count?: number;
    accent?: boolean;
  }> = [
    { key: 'active', label: 'All active', target: { kind: 'active' }, icon: Layers, count: counts?.active },
    {
      key: 'proposals',
      label: 'Proposals',
      target: { kind: 'proposals' },
      icon: Inbox,
      count: pendingProposals,
      accent: pendingProposals > 0,
    },
    { key: 'personal', label: 'Personal', target: { kind: 'personal' }, icon: User, count: counts?.personal },
    {
      key: 'needs_verification',
      label: 'Needs check',
      target: { kind: 'needs_verification' },
      icon: CheckCircle2,
      count: counts?.needsVerification,
    },
    {
      key: 'expiring_soon',
      label: 'Expiring soon',
      target: { kind: 'expiring_soon' },
      icon: Clock,
      count: counts?.expiringSoon,
    },
    {
      key: 'archived',
      label: 'Archived & forgotten',
      target: { kind: 'archived' },
      icon: Archive,
      count: counts?.archived,
    },
  ];

  const isSelected = (target: MemorySidebarView): boolean => {
    if (view.kind !== target.kind) return false;
    if (view.kind === 'space' && target.kind === 'space') {
      return view.spaceId === target.spaceId;
    }
    return true;
  };

  const hubSummary =
    spokeStatus?.role === 'spoke'
      ? {
          dotClass: 'bg-accent',
          label: spokeStatus.hubUrl ? `Spoke · ${spokeStatus.hubUrl.replace(/^https?:\/\//, '')}` : 'Spoke mode',
        }
      : hostStatus?.state === 'running'
        ? {
            dotClass: 'bg-[hsl(var(--success))]',
            label: `Hub · ${hostStatus.boundAddr ?? hostStatus.configuredBindAddr}`,
          }
        : hubStatusFailed
          ? {
              dotClass: 'bg-[hsl(var(--warning))]',
              label: 'Hub status unavailable',
            }
          : {
              dotClass: 'bg-text-muted/50',
              label: 'On this device only',
            };

  return (
    <aside
      aria-label="Memory views"
      className="flex w-[228px] shrink-0 flex-col border-r border-border-subtle bg-surface-sunken/70"
    >
      <SidebarHeader title="Memory" />

      <nav className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
        <div className="space-y-0.5">
          {navItems.map((item) => {
            const Icon = item.icon;
            const active = isSelected(item.target);
            return (
              <button
                key={item.key}
                type="button"
                onClick={() => onSelectView(item.target)}
                aria-current={active ? 'page' : undefined}
                className={cn(
                  'group flex h-8 w-full items-center gap-2.5 rounded-lg px-2.5 text-left text-ui transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                  active
                    ? 'bg-surface font-semibold text-text-primary shadow-sm ring-1 ring-border-subtle'
                    : 'text-text-secondary hover:bg-[hsl(var(--text-primary)/0.045)] hover:text-text-primary',
                )}
              >
                <Icon
                  className={cn(
                    'h-4 w-4 shrink-0',
                    active ? 'text-accent' : 'text-text-muted group-hover:text-text-secondary',
                  )}
                  strokeWidth={1.7}
                  aria-hidden="true"
                />
                <span className="min-w-0 flex-1 truncate">{item.label}</span>
                {item.count !== undefined && item.count > 0 && (
                  <span
                    className={cn(
                      'shrink-0 rounded-full px-1.5 py-0.5 text-xxs font-medium tabular-nums',
                      item.accent
                        ? 'bg-accent text-accent-fg'
                        : 'text-text-muted',
                    )}
                  >
                    {item.count}
                  </span>
                )}
              </button>
            );
          })}
        </div>

        {(counts?.bySpace.length ?? 0) > 0 && (
          <div className="mt-5">
            <p className="px-2.5 pb-1.5 text-xxs font-medium uppercase tracking-wider text-text-tertiary">
              Spaces
            </p>
            <div className="space-y-0.5">
              {counts?.bySpace.map((space) => {
                const target: MemorySidebarView = {
                  kind: 'space',
                  spaceId: space.spaceId,
                  spaceName: space.spaceName,
                };
                const active = isSelected(target);
                const sens = normalizeSensitivity(space.sensitivity);
                const SensIcon =
                  sens === 'restricted'
                    ? Lock
                    : sens === 'sensitive'
                      ? ShieldAlert
                      : Shield;
                return (
                  <button
                    key={space.spaceId}
                    type="button"
                    onClick={() => onSelectView(target)}
                    aria-current={active ? 'page' : undefined}
                    className={cn(
                      'group flex h-8 w-full items-center gap-2 rounded-lg px-2.5 text-left text-ui transition-colors duration-fast focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
                      active
                        ? 'bg-surface font-semibold text-text-primary shadow-sm ring-1 ring-border-subtle'
                        : 'text-text-secondary hover:bg-[hsl(var(--text-primary)/0.045)] hover:text-text-primary',
                    )}
                  >
                    <SensIcon
                      className={cn(
                        'h-3.5 w-3.5 shrink-0',
                        sens === 'restricted'
                          ? 'text-[hsl(var(--danger-fg))]'
                          : sens === 'sensitive'
                            ? 'text-[hsl(var(--warning-fg))]'
                            : 'text-text-muted',
                      )}
                      strokeWidth={1.75}
                      aria-hidden="true"
                    />
                    <span className="min-w-0 flex-1 truncate">{space.spaceName}</span>
                    {space.activeCount > 0 && (
                      <span className="shrink-0 text-xxs tabular-nums text-text-muted">
                        {space.activeCount}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          </div>
        )}
      </nav>

      <div className="border-t border-border-subtle p-2.5">
        <div className="mb-1.5 flex items-center gap-2 px-1 text-xs text-text-muted">
          <span className={cn('h-2 w-2 shrink-0 rounded-full', hubSummary.dotClass)} />
          <span className="min-w-0 flex-1 truncate">{hubSummary.label}</span>
        </div>
        <button
          type="button"
          onClick={onOpenHubSettings}
          className="flex h-8 w-full items-center gap-2 rounded-lg px-2 text-xs font-medium text-text-secondary transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.045)] hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
        >
          <Settings2 className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} />
          <span>Manage Hub &amp; Access</span>
        </button>
      </div>
    </aside>
  );
}
