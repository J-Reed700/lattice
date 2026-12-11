import { useState, type FormEvent } from 'react';

import { Button } from '@/components/ui/button';
import { Checkbox } from '@/components/ui/Checkbox';
import { Input } from '@/components/ui/input';
import { Textarea } from '@/components/ui/textarea';

import {
  languageLabel,
  parseGlobs,
  STATUS_CHOICES,
  type ChangeStatus,
  type Filter,
  type RuleValue,
  type ValueRuleKind,
} from '../model/filter';

export interface FilterRuleEditorProps {
  kind: ValueRuleKind;
  filter: Filter;
  /** The languages in the files shown now, for the language rule to pick from. */
  languages: readonly string[];
  onApply: (value: RuleValue) => void;
  onCancel: () => void;
}

const toggle = <T,>(held: readonly T[], item: T): T[] =>
  held.includes(item) ? held.filter((candidate) => candidate !== item) : [...held, item];

/** One rule's value, edited in a popover; Enter or Apply keeps it, Cancel drops it. */
export function FilterRuleEditor({ kind, filter, languages, onApply, onCancel }: FilterRuleEditorProps) {
  const [statuses, setStatuses] = useState<readonly ChangeStatus[]>(filter.statuses ?? []);
  const [picked, setPicked] = useState<readonly string[]>(filter.languages ?? []);
  const [globs, setGlobs] = useState((kind === 'exclude' ? filter.exclude : filter.include).join('\n'));
  const [text, setText] = useState(filter.pathText ?? '');
  // What was picked stays listed, even when the files shown no longer have it.
  const choosable = [...new Set([...picked, ...languages])].sort((a, b) => languageLabel(a).localeCompare(languageLabel(b)));

  const value = (): RuleValue => {
    switch (kind) {
      case 'status':
        return { kind, statuses };
      case 'include':
      case 'exclude':
        return { kind, globs: parseGlobs(globs) };
      case 'pathText':
        return { kind, text };
      case 'language':
        return { kind, languages: picked };
    }
  };

  const empty =
    (kind === 'status' && statuses.length === 0) ||
    (kind === 'language' && picked.length === 0) ||
    ((kind === 'include' || kind === 'exclude') && parseGlobs(globs).length === 0) ||
    (kind === 'pathText' && text.trim() === '');

  const submit = (event: FormEvent) => {
    event.preventDefault();
    if (!empty) onApply(value());
  };

  return (
    <form onSubmit={submit} className="flex flex-col gap-3">
      {kind === 'status' && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1 text-xs font-medium text-text-secondary">Show files that were</legend>
          {STATUS_CHOICES.map((choice) => (
            <Checkbox
              key={choice.status}
              label={choice.label}
              checked={statuses.includes(choice.status)}
              onCheckedChange={() => setStatuses((held) => toggle(held, choice.status))}
            />
          ))}
        </fieldset>
      )}

      {(kind === 'include' || kind === 'exclude') && (
        <Textarea
          label={kind === 'include' ? 'Show only paths matching' : 'Hide paths matching'}
          helperText="One pattern per line, written as in a .gitignore."
          value={globs}
          rows={4}
          placeholder={'src/**/*.rs\ndocs/'}
          onChange={(event) => setGlobs(event.target.value)}
          className="font-mono text-xs"
        />
      )}

      {kind === 'pathText' && (
        <Input
          label="Path contains"
          value={text}
          placeholder="auth"
          helperText="Not case sensitive."
          onChange={(event) => setText(event.target.value)}
        />
      )}

      {kind === 'language' && (
        <fieldset className="flex flex-col gap-2">
          <legend className="mb-1 text-xs font-medium text-text-secondary">Show files written in</legend>
          {choosable.length === 0 ? (
            <p className="text-xs text-text-muted">No languages to choose from in these files.</p>
          ) : (
            choosable.map((language) => (
              <Checkbox
                key={language}
                label={languageLabel(language)}
                checked={picked.includes(language)}
                onCheckedChange={() => setPicked((held) => toggle(held, language))}
              />
            ))
          )}
        </fieldset>
      )}

      <div className="flex justify-end gap-2">
        <Button type="button" variant="outline" size="sm" onClick={onCancel}>
          Cancel
        </Button>
        <Button type="submit" size="sm" disabled={empty}>
          Apply
        </Button>
      </div>
    </form>
  );
}
