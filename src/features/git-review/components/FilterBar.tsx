import { useEffect, useState } from 'react';

import { Plus, X } from 'lucide-react';

import { Button } from '@/components/ui/button';
import { Menu, MenuItem } from '@/components/ui/Menu';
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover';
import { Tooltip, TooltipContent, TooltipTrigger } from '@/components/ui/tooltip';
import type * as Wire from '@/lib/bindings';
import { cn } from '@/lib/utils';

import { FilterRuleEditor } from './FilterRuleEditor';
import {
  activeRules,
  describeRule,
  FILTER_RULES,
  isRuleActive,
  ruleSpec,
  summarizeHidden,
  takesValue,
  withoutRule,
  withRule,
  type Filter,
  type FilterRuleKind,
} from '../model/filter';

/** A request to open one rule's editor, from outside the bar (the `/` key). */
export interface FilterEditRequest {
  kind: FilterRuleKind;
}

export interface FilterBarProps {
  filter: Filter;
  onChange: (filter: Filter) => void;
  /** The languages in the files shown now, for the language rule to pick from. */
  languages: readonly string[];
  /** What the filter hides, as the backend counted it. */
  hiddenBy: Wire.FileChangeListDto['hiddenBy'];
  request?: FilterEditRequest | null;
  /** The request was taken up: whoever holds it lets it go, so a bar that is mounted again does not take it up again. */
  onRequestHandled?: () => void;
}

const CHIP_CLASS =
  'inline-flex h-7 max-w-full min-w-0 items-center rounded-full border border-border-default bg-surface text-xs text-text-primary shadow-control';
const FOCUS_CLASS = 'focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring';

interface RuleChipProps {
  kind: FilterRuleKind;
  filter: Filter;
  languages: readonly string[];
  /** Being added: no value yet, so nothing to remove. */
  draft: boolean;
  editing: boolean;
  onEditingChange: (editing: boolean) => void;
  onChange: (filter: Filter) => void;
}

/** One rule: its words, a way to edit its value, and a way to remove it. */
function RuleChip({ kind, filter, languages, draft, editing, onEditingChange, onChange }: RuleChipProps) {
  const label = draft ? `${ruleSpec(kind).menuLabel}…` : describeRule(filter, kind);
  return (
    <span className={CHIP_CLASS}>
      {takesValue(kind) ? (
        <Popover open={editing} onOpenChange={onEditingChange}>
          <PopoverTrigger asChild>
            <button
              type="button"
              aria-label={`Edit filter: ${label}`}
              className={cn(
                'inline-flex h-full min-w-0 items-center rounded-full pl-2.5 transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.06)]',
                draft ? 'pr-2.5' : 'pr-1.5',
                FOCUS_CLASS,
              )}
            >
              <span className="truncate">{label}</span>
            </button>
          </PopoverTrigger>
          <PopoverContent align="start" className="w-72">
            <FilterRuleEditor
              kind={kind}
              filter={filter}
              languages={languages}
              onCancel={() => onEditingChange(false)}
              onApply={(value) => {
                onChange(withRule(filter, value));
                onEditingChange(false);
              }}
            />
          </PopoverContent>
        </Popover>
      ) : (
        <span className="truncate pl-2.5 pr-1.5">{label}</span>
      )}
      {!draft && (
        <button
          type="button"
          aria-label={`Remove filter: ${label}`}
          onClick={() => onChange(withoutRule(filter, kind))}
          className={cn(
            'mr-0.5 inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full text-text-muted transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.08)] hover:text-text-primary',
            FOCUS_CLASS,
          )}
        >
          <X className="h-3 w-3" strokeWidth={2} aria-hidden="true" />
        </button>
      )}
    </span>
  );
}

/**
 * The filter, as chips: one for each rule in force, with "+ Filter" for the
 * rest. Editing a chip changes the filter the file list is read through, and
 * the backend answers with what it now hides, which "N hidden" reports.
 */
export function FilterBar({ filter, onChange, languages, hiddenBy, request = null, onRequestHandled }: FilterBarProps) {
  /** The rule whose editor is open: one in force, or one being added. */
  const [editing, setEditing] = useState<FilterRuleKind | null>(null);
  const hidden = summarizeHidden(hiddenBy);
  const draftKind = editing !== null && takesValue(editing) && !isRuleActive(filter, editing) ? editing : null;
  const addable = FILTER_RULES.filter((rule) => !isRuleActive(filter, rule.kind));

  useEffect(() => {
    if (!request) return;
    setEditing(request.kind);
    onRequestHandled?.();
  }, [onRequestHandled, request]);

  return (
    <div role="group" aria-label="Filter" className="flex min-w-0 flex-wrap items-center gap-1.5">
      {activeRules(filter).map((kind) => (
        <RuleChip
          key={kind}
          kind={kind}
          filter={filter}
          languages={languages}
          draft={false}
          editing={editing === kind}
          onEditingChange={(open) => setEditing(open ? kind : null)}
          onChange={onChange}
        />
      ))}
      {draftKind && (
        <RuleChip
          kind={draftKind}
          filter={filter}
          languages={languages}
          draft
          editing
          onEditingChange={(open) => {
            if (!open) setEditing(null);
          }}
          onChange={onChange}
        />
      )}
      {addable.length > 0 && (
        <Menu
          label="Add a filter"
          align="start"
          className="w-64"
          trigger={
            <Button type="button" variant="ghost" size="sm" className="text-text-secondary">
              <Plus aria-hidden="true" />
              Filter
            </Button>
          }
        >
          {addable.map((rule) => (
            <MenuItem
              key={rule.kind}
              onSelect={() => {
                if (rule.takesValue) setEditing(rule.kind);
                else onChange(withRule(filter, { kind: rule.kind }));
              }}
            >
              {rule.menuLabel}
            </MenuItem>
          ))}
        </Menu>
      )}
      {hidden.total > 0 && (
        <Tooltip>
          <TooltipTrigger asChild>
            <span tabIndex={0} className={cn('rounded-sm px-1 text-xs tabular-nums text-text-muted', FOCUS_CLASS)}>
              {hidden.total.toLocaleString()} hidden
            </span>
          </TooltipTrigger>
          <TooltipContent side="bottom">{hidden.parts.join(' · ')}</TooltipContent>
        </Tooltip>
      )}
    </div>
  );
}
