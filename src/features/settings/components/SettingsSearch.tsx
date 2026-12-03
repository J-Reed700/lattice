/**
 * Instant `/` search input, global shortcut handler, and highlighted search results.
 */

import { Fragment, type RefObject, useEffect } from 'react';

import { ArrowRight, Search, X } from 'lucide-react';

import { Button } from '@/components/ui';

import { type SettingsSearchMatch } from './settingsRegistry';

function isEditableTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  const tag = target.tagName;
  return tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT';
}

function HighlightedText({ text, query }: { text: string; query: string }) {
  const trimmed = query.trim();
  if (!trimmed) return <>{text}</>;
  const tokens = trimmed
    .split(/\s+/)
    .filter(Boolean)
    .map((token) => token.replace(/[.*+?^${}()|[\]\\]/g, '\\$&'));
  if (tokens.length === 0) return <>{text}</>;
  const regex = new RegExp(`(${tokens.join('|')})`, 'gi');
  const parts = text.split(regex);
  return (
    <>
      {parts.map((part, index) =>
        index % 2 === 1 ? (
          <mark
            key={index}
            className="rounded-xs bg-accent/18 px-0.5 text-text-primary"
          >
            {part}
          </mark>
        ) : (
          <Fragment key={index}>{part}</Fragment>
        ),
      )}
    </>
  );
}

interface SettingsSearchInputProps {
  inputRef: RefObject<HTMLInputElement | null>;
  query: string;
  isSearching: boolean;
  topMatch: SettingsSearchMatch | undefined;
  onQueryChange: (next: string) => void;
  onSelectMatch: (match: SettingsSearchMatch) => void;
}

export function SettingsSearchInput({
  inputRef,
  query,
  isSearching,
  topMatch,
  onQueryChange,
  onSelectMatch,
}: SettingsSearchInputProps) {
  // Global `/` shortcut focuses Settings search when not already typing in a field.
  useEffect(() => {
    const handleKeyDown = (event: KeyboardEvent) => {
      if (event.key !== '/' || event.metaKey || event.ctrlKey || event.altKey) return;
      if (isEditableTarget(event.target)) return;
      event.preventDefault();
      inputRef.current?.focus();
      inputRef.current?.select();
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [inputRef]);

  return (
    <div className="px-2.5 pb-2 pt-2.5">
      <div className="relative">
        <Search
          className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted"
          strokeWidth={1.75}
          aria-hidden="true"
        />
        <input
          ref={inputRef}
          type="search"
          value={query}
          onChange={(event) => onQueryChange(event.target.value)}
          onKeyDown={(event) => {
            if (event.key === 'Escape') {
              if (query) {
                event.preventDefault();
                onQueryChange('');
              } else {
                inputRef.current?.blur();
              }
            } else if (event.key === 'Enter' && topMatch) {
              event.preventDefault();
              onSelectMatch(topMatch);
            }
          }}
          placeholder="Search settings…"
          aria-label="Search settings"
          className="h-8 w-full rounded-lg border border-border-default bg-surface pl-8 pr-8 text-ui text-text-primary shadow-control placeholder:text-text-muted outline-hidden transition-[border-color,box-shadow] duration-fast hover:border-border-strong focus:border-accent/60 focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-search-cancel-button]:hidden"
        />
        {isSearching ? (
          <button
            type="button"
            onClick={() => {
              onQueryChange('');
              inputRef.current?.focus();
            }}
            aria-label="Clear settings search"
            className="absolute right-1.5 top-1/2 inline-flex h-5 w-5 -translate-y-1/2 items-center justify-center rounded-sm text-text-muted transition-colors duration-fast hover:text-text-primary focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X className="h-3.5 w-3.5" aria-hidden="true" />
          </button>
        ) : (
          <kbd
            aria-hidden="true"
            className="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 rounded border border-border-default bg-surface-sunken px-1.5 py-0.5 font-sans text-[10px] font-medium leading-none text-text-tertiary"
          >
            /
          </kbd>
        )}
      </div>
    </div>
  );
}

interface SettingsSearchResultsProps {
  query: string;
  matches: SettingsSearchMatch[];
  onClear: () => void;
  onSelectMatch: (match: SettingsSearchMatch) => void;
}

export function SettingsSearchResults({
  query,
  matches,
  onClear,
  onSelectMatch,
}: SettingsSearchResultsProps) {
  return (
    <section aria-label="Settings search results">
      <div className="mb-6 flex items-baseline justify-between gap-4 border-b border-border-subtle pb-4">
        <div>
          <h1 className="font-sans text-2xl font-semibold tracking-[-0.025em] text-text-primary">
            Search results
          </h1>
          <p className="mt-1 text-sm text-text-tertiary">
            {matches.length === 0
              ? `No settings match “${query}”.`
              : `${matches.length} ${matches.length === 1 ? 'setting' : 'settings'} matching “${query}”`}
          </p>
        </div>
        <Button type="button" variant="ghost" size="sm" onClick={onClear}>
          Clear search
        </Button>
      </div>

      {matches.length === 0 ? (
        <div className="py-12 text-center">
          <p className="text-sm text-text-secondary">
            Try searching for a setting name like &ldquo;theme&rdquo;, &ldquo;reranker&rdquo;,
            &ldquo;temperature&rdquo;, &ldquo;backup&rdquo;, or &ldquo;ollama&rdquo;.
          </p>
        </div>
      ) : (
        <div className="divide-y divide-border-subtle border-b border-border-subtle">
          {matches.map((match) => (
            <button
              key={match.item.id}
              type="button"
              onClick={() => onSelectMatch(match)}
              className="group flex w-full items-center justify-between gap-4 py-3.5 text-left transition-colors duration-fast hover:bg-[hsl(var(--text-primary)/0.03)] focus-visible:outline-hidden focus-visible:ring-2 focus-visible:ring-ring"
            >
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-baseline gap-2">
                  <span className="text-sm font-medium text-text-primary">
                    <HighlightedText text={match.item.label} query={query} />
                  </span>
                  <span className="text-xs text-text-muted">
                    <HighlightedText text={match.domain.label} query={query} />
                    {' · '}
                    <HighlightedText text={match.tab.label} query={query} />
                  </span>
                </div>
                <p className="mt-0.5 text-xs leading-relaxed text-text-tertiary">
                  <HighlightedText text={match.item.description} query={query} />
                </p>
              </div>
              <ArrowRight
                className="h-4 w-4 shrink-0 text-text-muted transition-transform duration-fast group-hover:translate-x-0.5 group-hover:text-text-primary"
                aria-hidden="true"
              />
            </button>
          ))}
        </div>
      )}
    </section>
  );
}
