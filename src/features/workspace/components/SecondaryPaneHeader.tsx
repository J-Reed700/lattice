import { ArrowLeftRight, Check, ChevronDown, ExternalLink, X } from 'lucide-react';

import { Menu, MenuItem } from '@/components/ui/Menu';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import { cn } from '@/lib/utils';

import { WORKSPACE_SURFACE_REGISTRY } from './surfaceRegistry';
import { getWorkspaceSurface, WORKSPACE_SURFACES, type WorkspaceSurfaceId } from '../model/surfaces';

export interface SecondaryPaneHeaderProps {
  surface: WorkspaceSurfaceId;
  canSwap: boolean;
  onSelectSurface: (surface: WorkspaceSurfaceId) => void;
  onSwapPanes: () => void;
  onPopOut: () => void;
  onClose: () => void;
}

const ACTION_BTN_CLASS =
  'inline-flex h-7 w-7 items-center justify-center rounded-md text-text-tertiary transition-colors duration-fast hover:bg-surface-raised hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40';

export function SecondaryPaneHeader({
  surface,
  canSwap,
  onSelectSurface,
  onSwapPanes,
  onPopOut,
  onClose,
}: SecondaryPaneHeaderProps) {
  const currentMeta = getWorkspaceSurface(surface);
  const CurrentIcon = WORKSPACE_SURFACE_REGISTRY[surface].icon;

  return (
    <header
      data-testid="workspace-secondary-header"
      className="flex h-10 shrink-0 items-center justify-between gap-2 border-b border-border-subtle bg-surface/70 px-2.5"
    >
      <Menu
        label="Switch split pane surface"
        align="start"
        className="w-52"
        trigger={
          <button
            type="button"
            aria-label={`Switch split pane surface (${currentMeta.label})`}
            className={cn(
              'inline-flex h-7 max-w-[200px] items-center gap-1.5 rounded-md px-2 text-ui font-medium text-text-primary transition-colors duration-fast',
              'hover:bg-surface-raised focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring',
            )}
          >
            <CurrentIcon className="h-3.5 w-3.5 shrink-0 text-accent" strokeWidth={1.75} aria-hidden="true" />
            <span className="truncate">{currentMeta.label}</span>
            <ChevronDown className="h-3.5 w-3.5 shrink-0 text-text-muted" strokeWidth={1.75} aria-hidden="true" />
          </button>
        }
      >
        {WORKSPACE_SURFACES.map((option) => {
          const OptionIcon = WORKSPACE_SURFACE_REGISTRY[option.id].icon;
          const isCurrent = option.id === surface;
          return (
            <MenuItem
              key={option.id}
              aria-current={isCurrent ? 'page' : undefined}
              onSelect={() => onSelectSurface(option.id)}
            >
              <OptionIcon strokeWidth={1.75} aria-hidden="true" />
              <span className="flex-1 truncate">{option.label}</span>
              {isCurrent && <Check className="h-3.5 w-3.5 shrink-0 text-accent" strokeWidth={2} aria-hidden="true" />}
            </MenuItem>
          );
        })}
      </Menu>

      <div className="flex items-center gap-0.5">
        <Tooltip delayDuration={400}>
          <TooltipTrigger asChild>
            <button
              type="button"
              onClick={onSwapPanes}
              disabled={!canSwap}
              aria-label="Swap split panes"
              className={ACTION_BTN_CLASS}
            >
              <ArrowLeftRight className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="bottom">
            {canSwap ? 'Swap split panes' : 'Switch primary pane to a workspace surface to swap'}
          </TooltipContent>
        </Tooltip>

        <Tooltip delayDuration={400}>
          <TooltipTrigger asChild>
            <button
              type="button"
              onClick={onPopOut}
              aria-label="Open in new window"
              className={ACTION_BTN_CLASS}
            >
              <ExternalLink className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="bottom">Open {currentMeta.label} in new window</TooltipContent>
        </Tooltip>

        <Tooltip delayDuration={400}>
          <TooltipTrigger asChild>
            <button
              type="button"
              onClick={onClose}
              aria-label="Close split pane"
              className={ACTION_BTN_CLASS}
            >
              <X className="h-3.5 w-3.5" strokeWidth={1.75} aria-hidden="true" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="bottom">Close split pane</TooltipContent>
        </Tooltip>
      </div>
    </header>
  );
}
