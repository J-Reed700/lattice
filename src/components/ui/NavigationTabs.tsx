import type { ReactNode } from 'react';

import { cn } from '@/lib/utils';

import { Tabs, TabsList, TabsTrigger } from './tabs';
import './interactions.css';

/** An option with an icon puts its label in `.ui-navigation-label`, which a narrow place may hide; the label is then the tab's tooltip. */
type NavigationOption<T extends string> = { id: T; label: string; icon?: ReactNode; badge?: ReactNode };

/** Manual activation lets a workspace save drafts before changing its panel. */
export function NavigationTabs<T extends string>({ label, value, options, onValueChange, onReselect, disabled, appearance = 'underline', idPrefix, panelId, actions, className }: {
  label: string;
  value: T;
  options: ReadonlyArray<NavigationOption<T>>;
  onValueChange: (value: T) => void;
  /** A press on the tab that is already selected; Radix reports no change then. */
  onReselect?: (value: T) => void;
  disabled?: boolean;
  appearance?: 'underline' | 'segmented';
  idPrefix?: string;
  panelId?: string;
  actions?: ReactNode;
  className?: string;
}) {
  return <Tabs variant={appearance === 'underline' ? 'underline' : 'pill'} value={value} onValueChange={(next) => onValueChange(next as T)} activationMode="manual" className={cn('ui-navigation-tabs', `ui-navigation-tabs--${appearance}`, className)}>
    <TabsList aria-label={label} className="ui-navigation-tablist">
      {options.map((option) => <TabsTrigger key={option.id} id={idPrefix ? `${idPrefix}-${option.id}` : undefined} value={option.id} aria-controls={panelId} disabled={disabled} className="ui-navigation-tab" title={option.icon ? option.label : undefined} onMouseDown={(event) => { if (event.button === 0 && !event.ctrlKey && option.id === value) onReselect?.(option.id); }} onKeyDown={(event) => { if ((event.key === 'Enter' || event.key === ' ') && option.id === value) onReselect?.(option.id); }}>{option.icon}{option.icon ? <span className="ui-navigation-label">{option.label}</span> : option.label}{option.badge != null && <span className="ui-navigation-badge">{option.badge}</span>}</TabsTrigger>)}
    </TabsList>
    {actions && <div className="ui-navigation-actions">{actions}</div>}
  </Tabs>;
}
